//! Schema-guided repairs: the `schema-*` kinds a projection applies to the recovered value.
//!
//! Each kind is a `recover` switch; all are on by default except the typo match (HLD). With every
//! switch off the projection never enters this module, and without the `schema` feature it is absent. A schema steers here and never judges: a fit only
//! moves the value toward what the author evidently meant (a key they misspelled, a number they
//! quoted, a member nobody asked for), and every fit is reported with its path. Nothing is invented,
//! so a member the input never spelled cannot appear.

use super::{AzaJsonSchema, INTEGER, NUMBER, Node, STRING, type_bits};
use crate::json_number_syntax::plain_number;
use crate::number;
use crate::report::{AzaJsonPathStep, AzaJsonSourcePath, AzaJsonSwitchableRepair};
use crate::schema::AzaJsonFit;
use crate::value::{AzaJson, AzaJsonBuilder, AzaJsonDocument, AzaJsonNumber, AzaJsonString};
use alloc::vec::Vec;

/// Which `schema-*` kinds to apply, read once from the parser's switches.
#[derive(Clone, Copy)]
pub(crate) struct Fitting {
    pub key_alias: bool,
    pub key_typo: bool,
    pub number_cast: bool,
    pub extra_key: bool,
    pub exact_numbers: bool,
}

impl Fitting {
    /// Whether any kind is on; the projection skips the walk entirely when none is.
    pub(crate) const fn any(self) -> bool {
        self.key_alias || self.key_typo || self.number_cast || self.extra_key
    }
}

impl AzaJsonSchema {
    /// Applies the switched-on kinds to `value` and returns what changed, in walk order.
    ///
    /// A read-only pass finds the fits; only when one applies does a second pass emit the fitted
    /// value through a [`AzaJsonBuilder`], since most values need no fit and a copy would be waste.
    /// Built values are never edited: what follows a value in the document would have to move. The passes
    /// share one walk, so union verdicts (keyed by container address) stay valid: the source value
    /// does not move between them.
    pub(crate) fn fit<'a>(&self, value: &mut AzaJsonDocument<'a>, how: Fitting) -> Vec<AzaJsonFit> {
        let mut walk = super::walk::Walk::new(self, Some(how));
        let fits = self.fit_pass(value.root(), how, &mut walk, None);
        if !fits.is_empty() {
            let mut out = AzaJsonBuilder::default();
            self.fit_pass(value.root(), how, &mut walk, Some(&mut out));
            // The fitted value borrows the one it replaces, so it is detached before taking its
            // place: strings are copied, but only on this path, where a fit already rebuilds it.
            if let Some(fitted) = out.finish().map(AzaJsonDocument::into_owned) {
                *value = fitted;
            }
        }
        fits
    }

    /// One preorder walk of `value`; with `out`, it also emits the fitted value there.
    ///
    /// The walk keeps its own stack, because a host frame per level aborts on deep input. Each entry
    /// carries the depth of its parent and its own step, so the shared path is cut back to the parent
    /// before the step is added: entries leave the stack in preorder, siblings in order. A container
    /// pushes its `Close` below its members, so the emitted value closes where the source did.
    fn fit_pass<'a>(
        &self,
        value: AzaJson<'a>,
        how: Fitting,
        walk: &mut super::walk::Walk<'_>,
        mut out: Option<&mut AzaJsonBuilder<'a>>,
    ) -> Vec<AzaJsonFit> {
        let mut fits = Vec::new();
        let mut path: AzaJsonSourcePath<'static> = Vec::new();
        let mut pending = alloc::vec![Pass::Visit(Some(0), value, 0, None, None)];
        while let Some(entry) = pending.pop() {
            let Pass::Visit(node, value, depth, step, key) = entry else {
                if let Some(out) = out.as_deref_mut() {
                    out.close();
                }
                continue;
            };
            if let (Some(out), Some(key)) = (out.as_deref_mut(), key) {
                out.key(key);
            }
            path.truncate(depth);
            path.extend(step);
            let Some(node) = node else {
                if let Some(out) = out.as_deref_mut() {
                    out.value(value.clone());
                }
                continue;
            };
            // Union branches are chosen by what the value fits after these same repairs.
            let members = walk.members(node, value.clone(), None);
            let depth = path.len();
            match &value {
                AzaJson::String(text) => {
                    let cast = how
                        .number_cast
                        .then(|| self.cast(&members, text, how.exact_numbers))
                        .flatten();
                    if cast.is_some() {
                        fits.push(fit(SchemaNumberCast, &path, None));
                    }
                    if let Some(out) = out.as_deref_mut() {
                        out.value(cast.map_or_else(|| value.clone(), AzaJson::Number));
                    }
                }
                AzaJson::Object(object) => {
                    let rest = self.additional(&members);
                    // Names the schema knows: its properties, and required names it does not
                    // describe (those take the `additionalProperties` schema, as in JSON Schema).
                    let mut declared: Vec<(&AzaJsonString<'static>, Option<usize>)> = Vec::new();
                    for checks in members.iter().filter_map(|&member| self.checks(member)) {
                        let described =
                            checks.properties.iter().map(|(name, at)| (name, Some(*at)));
                        let required = checks.required.iter().map(|name| (name, rest));
                        for (name, at) in described.chain(required) {
                            if !declared.iter().any(|(known, _)| *known == name) {
                                declared.push((name, at));
                            }
                        }
                    }
                    // Only a schema that forbids other members (`additionalProperties: false`, a
                    // closed type) makes an undeclared key droppable: an allowed member is data.
                    let closed = matches!(
                        rest.and_then(|at| self.nodes.get(at)),
                        Some(Node::Bool(false))
                    );
                    let entries = object.members();
                    // A schema that declares no members says nothing about keys, so it renames and
                    // drops nothing.
                    let undeclared = entries.clone().any(|(key, _)| {
                        !declared.iter().any(|(name, _)| key.bytes() == name.bytes())
                    });
                    let mut kept: Vec<(AzaJsonString<'a>, AzaJson<'a>)> =
                        Vec::with_capacity(entries.len());
                    if undeclared && (how.key_alias || how.key_typo || how.extra_key) {
                        // An exact key always beats an alias: a field the input already spelled
                        // is never the target of a guess.
                        let spelled: Vec<bool> = declared
                            .iter()
                            .map(|(name, _)| {
                                entries.clone().any(|(key, _)| key.bytes() == name.bytes())
                            })
                            .collect();
                        for (key, member) in entries {
                            if declared.iter().any(|(name, _)| key.bytes() == name.bytes()) {
                                kept.push((key, member));
                            } else if let Some((target, kind)) =
                                alias(&key, &declared, &spelled, how)
                            {
                                fits.push(fit(kind, &path, Some(target)));
                                // Two aliases of one field resolve like duplicate keys: the
                                // first position, the last value. Only an alias can collide,
                                // since the source keys are already distinct.
                                match kept
                                    .iter_mut()
                                    .find(|(name, _)| name.bytes() == target.bytes())
                                {
                                    Some(slot) => slot.1 = member,
                                    None => kept.push((target.clone(), member)),
                                }
                            } else if how.extra_key && closed {
                                fits.push(fit(SchemaExtraKey, &path, Some(&key)));
                            } else {
                                kept.push((key, member));
                            }
                        }
                    } else {
                        // Mapped so each key reborrows for `kept`, which also holds schema names; extending with
                        // `entries` directly fails to shorten the lifetime.
                        #[expect(
                            clippy::map_identity,
                            reason = "the closure is the lifetime coercion"
                        )]
                        kept.extend(entries.map(|(key, member)| (key, member)));
                    }
                    if let Some(out) = out.as_deref_mut() {
                        out.open_as(true, object.null_prototype(), true);
                    }
                    pending.push(Pass::Close);
                    pending.extend(kept.into_iter().rev().map(|(key, member)| {
                        let child = declared
                            .iter()
                            .find(|(name, _)| key.bytes() == name.bytes())
                            .map_or(rest, |(_, at)| *at);
                        let step = AzaJsonPathStep::Key(key.clone().into_owned());
                        Pass::Visit(child, member, depth, Some(step), Some(key.clone()))
                    }));
                }
                AzaJson::Array(items) => {
                    if let Some(out) = out.as_deref_mut() {
                        out.open_array();
                    }
                    pending.push(Pass::Close);
                    pending.extend(items.iter().enumerate().rev().map(|(at, item)| {
                        let step = AzaJsonPathStep::Index(at);
                        Pass::Visit(self.item(&members, at), item, depth, Some(step), None)
                    }));
                }
                _ => {
                    if let Some(out) = out.as_deref_mut() {
                        out.value(value.clone());
                    }
                }
            }
        }
        fits
    }

    /// The number `text` spells, when the schema here wants a number and no string, and the text is
    /// a plain JSON number (no sign, radix or spacing repair): those would be guesses on top of the
    /// cast. An integer-only field takes only an integral value.
    pub(super) fn cast(
        &self,
        members: &[usize],
        text: &AzaJsonString<'_>,
        exact_numbers: bool,
    ) -> Option<AzaJsonNumber<'static>> {
        let mut wanted = 0;
        for &member in members {
            let types = self.checks(member)?.types?;
            if types & STRING != 0 {
                return None;
            }
            wanted |= types;
        }
        if wanted & (NUMBER | INTEGER) == 0 {
            return None;
        }
        let text = text.text().filter(|text| plain_number(text))?;
        let number = number::read(&text, exact_numbers)?.into_owned();
        let fits = type_bits(&AzaJson::Number(number.clone())) & wanted != 0;
        fits.then_some(number)
    }
}

/// A fit walk entry: a value to visit (schema node, value, parent depth, path step, emitted key),
/// or the end of a container the emitting pass must close.
enum Pass<'a> {
    Visit(
        Option<usize>,
        AzaJson<'a>,
        usize,
        Option<AzaJsonPathStep<'static>>,
        Option<AzaJsonString<'a>>,
    ),
    Close,
}

use AzaJsonSwitchableRepair::{SchemaExtraKey, SchemaKeyAlias, SchemaKeyTypo, SchemaNumberCast};

fn fit(
    kind: AzaJsonSwitchableRepair,
    path: &AzaJsonSourcePath<'static>,
    key: Option<&AzaJsonString<'_>>,
) -> AzaJsonFit {
    let mut path = path.clone();
    path.extend(key.map(|key| AzaJsonPathStep::Key(key.clone().into_owned())));
    AzaJsonFit {
        kind,
        path,
        value_index: 0,
    }
}

/// The one declared, not yet spelled field `key` names, and the kind that names it: `SchemaKeyAlias`
/// when equal once case, `_` and `-` are ignored; else `SchemaKeyTypo` when, for keys of 4+
/// characters (where one edit is a typo rather than another word), within one insertion, deletion,
/// substitution or adjacent swap. Two candidates on a rung are ambiguous and the key stays as
/// written; any equal candidate, even an ambiguous one, stops the typo rung, which is the weaker
/// evidence.
pub(super) fn alias<'s>(
    key: &AzaJsonString<'_>,
    declared: &[(&'s AzaJsonString<'static>, Option<usize>)],
    spelled: &[bool],
    how: Fitting,
) -> Option<(&'s AzaJsonString<'static>, AzaJsonSwitchableRepair)> {
    if !how.key_alias && !how.key_typo {
        return None;
    }
    let key = normal(&key.text()?);
    let open: Vec<(&'s AzaJsonString<'static>, Vec<char>)> = declared
        .iter()
        .zip(spelled)
        .filter(|(_, spelled)| !**spelled)
        .filter_map(|((name, _), _)| Some((*name, normal(&name.text()?))))
        .collect();
    if open.iter().any(|(_, name)| *name == key) {
        let equal = unique(open.iter().filter(|(_, name)| *name == key));
        return equal
            .filter(|_| how.key_alias)
            .map(|name| (name, SchemaKeyAlias));
    }
    if !how.key_typo || key.len() < 4 {
        return None;
    }
    unique(open.iter().filter(|(_, name)| one_edit(&key, name))).map(|name| (name, SchemaKeyTypo))
}

/// The only candidate, or none when there are zero or several.
fn unique<'s, 'c>(
    mut found: impl Iterator<Item = &'c (&'s AzaJsonString<'static>, Vec<char>)>,
) -> Option<&'s AzaJsonString<'static>>
where
    's: 'c,
{
    let first = found.next()?;
    found.next().is_none().then_some(first.0)
}

fn normal(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `a` and `b` differ by exactly one insertion, deletion, substitution or adjacent swap
/// (restricted Damerau-Levenshtein distance 1). O(n), no table: past the common prefix, the rest
/// must match after skipping one character on one or both sides, or after one swap.
fn one_edit(a: &[char], b: &[char]) -> bool {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    match a.len().abs_diff(b.len()) {
        0 if a.is_empty() => false,
        0 => a[1..] == b[1..] || (a.len() >= 2 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..]),
        1 if a.len() > b.len() => a[1..] == *b,
        1 => *a == b[1..],
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{normal, one_edit, plain_number};

    #[test]
    fn one_edit_covers_each_typo_and_refuses_two() {
        let e = |a: &str, b: &str| one_edit(&normal(a), &normal(b));
        assert!(e("naem", "name") && e("nme", "name") && e("namee", "name") && e("nane", "name"));
        assert!(!e("name", "name") && !e("nmae2", "name") && !e("title", "name"));
    }

    #[test]
    fn plain_number_is_the_json_grammar() {
        for good in ["0", "-1", "12.5", "1e9", "-0.5E-3"] {
            assert!(plain_number(good), "{good}");
        }
        for bad in [
            "", "-", "01", "1.", ".5", "+1", "1e", "0x10", " 1", "1_000", "NaN",
        ] {
            assert!(!plain_number(bad), "{bad}");
        }
    }
}
