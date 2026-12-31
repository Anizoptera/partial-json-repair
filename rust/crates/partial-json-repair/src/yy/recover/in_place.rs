//! The report entries of what the clean loop repaired in passing.
//!
//! The loop tells only where its last repair ends. Up to there the text is walked once more here,
//! which a caller without a report never pays for. Text full of such spellings cost a report half as
//! much again when recovery read it token by token.

use alloc::vec::Vec;

use super::super::{Kind, NONE, Val, Want, kind_of};
use super::{KEYLESS, Recovery, Step};
use crate::chars::{CommentEnd, comment_end};
use crate::report::{AzaJsonRepairKind, AzaJsonSourcePath, AzaJsonSwitchableRepair as Repair};

/// How close the last two repairs stand, in bytes, where the clean loop is to repair in passing. One
/// repair in 26 bytes already cost a sixth more with its stretch read twice (`line-cmt` in `shapes.ts`),
/// four in as many a third less.
const DENSE: usize = 24;

/// An open container.
#[derive(Clone, Copy, Default)]
struct Around {
    at: usize,
    /// How many items it holds up to here, one still open included.
    items: usize,
}

/// The containers open where the walk stands, outermost first: of those open before it, and of those it
/// opened itself.
struct Open<'a> {
    before: &'a mut [Around],
    since: Vec<Around>,
}

impl Open<'_> {
    fn last(&mut self) -> Option<&mut Around> {
        self.since.last_mut().or(self.before.last_mut())
    }

    fn close(&mut self) {
        if self.since.pop().is_none()
            && let Some((_, rest)) = core::mem::take(&mut self.before).split_last_mut()
        {
            self.before = rest;
        }
    }
}

impl Recovery<'_, '_> {
    /// [`Self::clean`] for a caller who wants a report.
    #[cold]
    #[inline(never)]
    pub(super) fn clean_logged(&mut self) -> bool {
        // Those open now, innermost first: closed, they no longer tell what stands around them. Kept
        // here, they cost a short record no allocation.
        let mut open = [Around::default(); 8];
        // A repair far from the last one is cheaper to read by itself than its stretch twice.
        let dense = matches!(&*self.log.repairs, [.., one, next]
            if next.at.wrapping_sub(one.at) < DENSE);
        let mut followed = !dense
            || self.live.is_some()
            || self.kept.is_some()
            || self.places.is_some()
            || self.room.is_some()
            || self.stand.dropping.is_some();
        #[cfg(feature = "select")]
        {
            followed |= self.picks.is_some();
        }
        if followed {
            return self.clean(None);
        }
        let (mut depth, mut next) = (0, self.stand.open);
        while next != NONE {
            let Some(open) = open.get_mut(depth) else {
                return self.clean(None);
            };
            let Val { tag, payload } = self.vals[next];
            *open = Around {
                at: next,
                items: (tag >> 8) as usize,
            };
            (depth, next) = (depth + 1, payload as usize);
        }
        let open = &mut open[..depth];
        open.reverse();
        let (at, written, want) = (self.stand.at, self.vals.len(), self.stand.want);
        let mut last = 0;
        let closed = self.clean(Some(&mut last));
        if last > at {
            let around = Open {
                before: open,
                since: Vec::new(),
            };
            self.log_in_place(around, at..self.stand.at.min(last + 1), written, want);
        }
        closed
    }

    /// Lists the repairs in `source`, which the clean loop read from where value `next` came next and
    /// `want` was due.
    fn log_in_place(
        &mut self,
        mut around: Open<'_>,
        source: core::ops::Range<usize>,
        mut next: usize,
        mut want: Want,
    ) {
        let json = self.json;
        let mut comma = None;
        let mut at = source.start;
        while at < source.end {
            let Some(&mut Around { at: open, .. }) = around.last() else {
                return;
            };
            let object = kind_of(self.vals[open].tag) == Kind::Object;
            let starts = at;
            let repair = match json[at] {
                b' ' | b'\t' | b'\n' | b'\r' => {
                    at += 1;
                    continue;
                }
                b':' => {
                    (at, want) = (at + 1, Want::Value);
                    continue;
                }
                b',' => {
                    comma = Some(at);
                    (at, want) = (at + 1, if object { Want::Key } else { Want::Value });
                    continue;
                }
                b'/' => {
                    let CommentEnd::Closed(end) = comment_end(json, json[at + 1], at + 2) else {
                        return;
                    };
                    let owner = if want == Want::Comma { open } else { next };
                    self.log_at(Repair::CommentRemoved, at, owner, &around, want, next);
                    at = end;
                    continue;
                }
                b'}' | b']' => {
                    if let Some(comma) = comma.take() {
                        self.log_at(Repair::TrailingComma, comma, open, &around, want, next);
                    }
                    around.close();
                    (at, want) = (at + 1, Want::Comma);
                    continue;
                }
                b'\'' => Some(Repair::SingleQuote),
                b'"' => None,
                _ if object && want == Want::Key => Some(Repair::UnquotedKey),
                b'T' | b'F' => Some(Repair::LiteralCase),
                b'N' => Some(Repair::NullAlias),
                _ => None,
            };
            comma = None;
            if let Some(repair) = repair {
                self.log_at(repair, starts, next, &around, want, next);
            }
            let Some(&value) = self.vals.get(next) else {
                return;
            };
            next += 1;
            let key = object && want == Want::Key;
            if !key && let Some(open) = around.last() {
                open.items += 1;
            }
            (at, want) = match kind_of(value.tag) {
                Kind::Array | Kind::Object => {
                    around.since.push(Around {
                        at: next - 1,
                        items: 0,
                    });
                    let object = kind_of(value.tag) == Kind::Object;
                    (at + 1, if object { Want::Key } else { Want::Value })
                }
                _ => (
                    Self::token_end(json, at, value),
                    if key { Want::Colon } else { Want::Comma },
                ),
            };
        }
    }

    fn log_at(
        &mut self,
        kind: Repair,
        at: usize,
        value: usize,
        around: &Open<'_>,
        want: Want,
        next: usize,
    ) {
        let path = self.lists_more().then(|| self.path_in(around, want, next));
        self.log_repair(
            AzaJsonRepairKind::Switchable(kind),
            self.log.origin.wrapping_add(at),
            path.unwrap_or_default(),
            value,
        );
    }

    /// [`Self::path`] of what stands in `around`, where value `next` comes next.
    fn path_in(&self, around: &Open<'_>, want: Want, next: usize) -> AzaJsonSourcePath<'static> {
        let mut steps = Vec::with_capacity(around.before.len() + around.since.len());
        let mut open = around.before.iter().chain(&around.since).peekable();
        while let Some(container) = open.next() {
            let child = open.peek().map(|child| child.at);
            if child.is_some_and(|child| self.vals[child].tag & KEYLESS != 0) {
                break;
            }
            if kind_of(self.vals[container.at].tag) != Kind::Object {
                steps.push(Step::Index(container.items - usize::from(child.is_some())));
            } else if child.is_some() || matches!(want, Want::Colon | Want::Value) {
                steps.push(Step::Key(self.string(child.unwrap_or(next) - 1)));
            }
        }
        steps
    }
}
