//! `..key` search: the values of the named keys, found without reading what stands between them.
//!
//! A vector search jumps from one `"label"` to the next (rsonpath's head-skipping), widened to
//! several labels: the earliest next occurrence of any is the next candidate, and each label is
//! searched again only once the scan passes its occurrence. An occurrence is a key when its opening
//! quote is not escaped and a colon follows, since an unescaped quote cannot stand inside a string.
//! Its value is read where it stands, and the search goes on behind it: matches inside come from the
//! values just read.
//!
//! Nothing else is checked. What the search passes over is taken for what it looks like, because no
//! answer rests on it.

use alloc::{borrow::Cow, vec::Vec};

use super::{
    Doc, DocHandle, Kind, SharedDoc,
    at_path::{Every, NONE_LISTED, Placed, value_at_path, value_from},
    excerpts::{Excerpt, Excerpts, closing_quote},
    found::{Alone, Found, Hit, Place},
    names::{searchable, spells_none},
    recover::{is_json, is_json_to, member_at},
};
use crate::{AzaJsonParser, AzaJsonPathSegment as Segment, selector::AnyDepth};

#[cfg(test)]
std::thread_local!(static RECOVERY_BYTES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) });

fn recovery_text(bytes: &[u8]) -> Cow<'_, str> {
    #[cfg(test)]
    RECOVERY_BYTES.set(RECOVERY_BYTES.get() + bytes.len());
    partial_json_repair_kernels::utf8_lossy(bytes)
}

/// The first key quote of a log record can look like the end of a string.
/// Include the next opener so truncation cannot manufacture an end of input.
fn record_window(input: &[u8], end: usize) -> Option<usize> {
    if !input[..end].ends_with(b"\n{\"") {
        return None;
    }
    let newline = end + input[end..].iter().position(|&b| b == b'\n')?;
    let next = input[newline..].trim_ascii_start();
    next.starts_with(b"{").then(|| input.len() - next.len() + 1)
}

/// Search advances monotonically. Once a member needs the remaining input,
/// its offset-preserving text also covers every later damaged match.
fn recover<'a>(
    input: &'a [u8],
    key: usize,
    excerpt: Excerpt,
    options: &AzaJsonParser,
    suffix: &mut Option<Cow<'a, str>>,
) -> Option<(Doc, usize)> {
    let settles = options.repairs_all();
    if settles
        && suffix.is_none()
        && let Excerpt::MissingBoundary(end) = excerpt
        && let Some(to) = record_window(input, end)
        && let Some(member) = member_at(
            recovery_text(&input[key..to]).as_ref().into(),
            options,
            true,
        )
    {
        return Some(member);
    }
    let text =
        suffix.get_or_insert_with(|| recovery_text(if settles { &input[key..] } else { input }));
    if !settles && matches!(text, Cow::Owned(_)) {
        return None;
    }
    let start = key.checked_sub(input.len() - text.len())?;
    member_at(text.get(start..)?.into(), options, false)
}

/// A value the search came to, read.
struct Reached<'r, 'a> {
    /// The key's opening quote, and where its value ends.
    key: usize,
    end: usize,
    /// The value's document, when recovery had to read it.
    recovered: Option<Doc>,
    /// Every match in it, the value itself first, each with the label that names it.
    matches: &'r [(usize, usize)],
    excerpts: &'r mut Excerpts<'a>,
}

/// Every value a key in `labels` names, in the order of the keys; a key repeated in one object
/// yields every member. `None`: another reader has to answer.
pub(crate) fn search<'a>(
    input: &'a [u8],
    labels: &AnyDepth,
    options: &AzaJsonParser,
) -> Option<Found<'a>> {
    let mut excerpts = Excerpts::of(input, false, options.max_depth.get());
    let (mut hits, mut keyed) = (Vec::new(), Vec::new());
    // The document of the excerpts comes first, once it is finished.
    let mut recovered: Vec<Doc> = Vec::new();
    reach(input, labels, options, &mut excerpts, &mut |reached| {
        let doc = reached.recovered.map_or(0, |doc| {
            recovered.push(doc);
            recovered.len()
        });
        keyed.push(Alone {
            start: reached.key,
            end: reached.end,
            value: reached.matches[0].0,
            hits: hits.len(),
        });
        hits.extend(reached.matches.iter().map(|&(at, label)| Hit {
            doc,
            at,
            selectors: labels.labels[label].1.clone(),
        }));
    })?;
    let docs = core::iter::once(excerpts.finish())
        .chain(recovered)
        .map(DocHandle::new)
        .collect();
    Some(Found::new(
        input,
        docs,
        hits,
        Place::Keys(keyed),
        crate::stored::Reads::of(options),
    ))
}

/// Hands `each` the matches of [`search`] one by one, as soon as each is read, and keeps none.
/// `None`, before any match: another reader has to answer.
pub(crate) fn search_each(
    input: &[u8],
    labels: &AnyDepth,
    options: &AzaJsonParser,
    each: &mut impl FnMut(&SharedDoc, usize),
) -> Option<()> {
    if !options.repairs_all() {
        return None;
    }
    let mut excerpts = Excerpts::of(input, false, options.max_depth.get());
    reach(input, labels, options, &mut excerpts, &mut |reached| {
        let recovered = reached.recovered.map(SharedDoc::from);
        let doc = match &recovered {
            Some(doc) => doc,
            None => reached.excerpts.doc(),
        };
        for &(at, _) in reached.matches {
            each(doc, at);
        }
        reached.excerpts.clear();
    })
}

/// The document that holds what was found below one key.
pub(crate) enum Holds<'r> {
    /// With what was read before, if that is kept.
    Shared(&'r SharedDoc),
    /// Recovery read the value alone.
    Alone(SharedDoc),
}

impl Holds<'_> {
    pub(crate) const fn doc(&self) -> &SharedDoc {
        match self {
            Self::Shared(doc) => doc,
            Self::Alone(doc) => doc,
        }
    }
}

/// What a path found below one key.
pub(crate) struct Below<'r> {
    pub(crate) holds: Holds<'r>,
    /// The values the path leads to. When `whole`, the value of the key alone, in which the path is
    /// still to be followed, and the key to be looked for again.
    pub(crate) values: &'r [Placed],
    pub(crate) whole: bool,
}

/// Follows `to` from the value of every key `label` on, without reading what stands beside: how
/// `..label` with more steps behind it is answered. `keeps`: the values stay in the document that is
/// returned. `None`, before the first of them: another reader has to answer.
///
/// A key inside the value of the same key is told by the next one found, and that value is read whole
/// then: its matches come in the order of the input, and no byte is walked once per key around it.
pub(crate) fn search_below(
    input: &[u8],
    label: &[u8],
    to: &[Segment<'_>],
    options: &AzaJsonParser,
    utf8: bool,
    keeps: bool,
    below: &mut impl FnMut(Below<'_>),
) -> Option<Doc> {
    if !options.repairs_all() || !searchable(label) {
        return None;
    }
    let depth = options.max_depth.get().checked_sub(to.len())?;
    let mut every = Every::of(input, utf8, depth, true);
    let mut listed = NONE_LISTED;
    let mut text = None;
    let (mut key, mut end) = next_key(input, 0, label);
    while key < input.len() {
        let before = every.excerpts.checkpoint();
        let known = end != UNSPELLED;
        if !known {
            end = closing_quote(input, key + 1).map_or(input.len(), |close| close + 1);
        }
        let start = value_after(input, end).filter(|&start| start < input.len());
        let Some(start) = start else {
            (key, end) = next_key(input, key + 1, label);
            continue;
        };
        // A nested label requires the whole enclosing value anyway.
        // Decide that before decoding an arbitrarily large first match.
        let next = (known && !to.is_empty()).then(|| next_key(input, start, label));
        if let Some(next) = next
            && !super::at_path::array_contains_label(input, start, next.0)
            && let Some(close) = every.follow(start, to, &mut listed)
            && next.0 >= close
        {
            if let Some(places) = &mut every.places
                && !places.is_empty()
            {
                below(Below {
                    holds: Holds::Shared(every.excerpts.doc()),
                    values: places,
                    whole: false,
                });
                places.clear();
                if !keeps {
                    every.excerpts.clear();
                }
            }
            (key, end) = next;
            continue;
        }
        every.excerpts.rewind(before);
        if let Some(places) = &mut every.places {
            places.clear();
        }
        let mut from = key + 1;
        let excerpt = if known {
            every.excerpts.read(start)
        } else {
            Excerpt::Damaged
        };
        if let Excerpt::Value { at, end } = excerpt {
            from = end;
            below(Below {
                holds: Holds::Shared(every.excerpts.doc()),
                values: &[(start, end, at)],
                whole: true,
            });
            if !keeps {
                every.excerpts.clear();
            }
        } else {
            let member = recover(input, key, excerpt, options, &mut text);
            if let Some((doc, len)) = member {
                from = from.max(key + len);
                if doc.bytes(Doc::ROOT + 1) == label {
                    below(Below {
                        holds: Holds::Alone(doc.into()),
                        values: &[(start, from, Doc::ROOT + 2)],
                        whole: true,
                    });
                }
            }
        }
        (key, end) = next_key(input, from, label);
    }
    Some(every.excerpts.finish())
}

/// The text of the value `path` leads to first. `None`: another reader has to answer, for want of a
/// match too.
pub(crate) fn first_match<'a>(
    input: &'a [u8],
    path: &[Segment<'_>],
    max_depth: usize,
) -> Option<&'a str> {
    let deep = |steps: &[Segment<'_>]| steps.iter().any(|step| matches!(step, Segment::AnyDepth));
    match path {
        [Segment::AnyDepth, Segment::Key(label), steps @ ..] if !deep(steps) => {
            first_below(input, label.bytes(), steps, max_depth)
        }
        _ if !deep(path) => value_at_path(input, path, true, max_depth),
        _ => None,
    }
}

/// What a path `..label` with `steps` behind it leads to first: the text of that value.
/// `None`: another reader has to answer, for want of a match too. Where the label stands nowhere this
/// search comes on top of that read, about a fifth of it: the caller is told how the whole root ended.
///
/// A match inside the value of the same key ends before the one around it, so where the label stands
/// in what was read the order is left to recovery. That also keeps any byte from being read once for
/// every key around it.
fn first_below<'a>(
    input: &'a [u8],
    label: &[u8],
    steps: &[Segment<'_>],
    max_depth: usize,
) -> Option<&'a str> {
    if !searchable(label) {
        return None;
    }
    let mut from = 0;
    loop {
        let (key, end) = next_key(input, from, label);
        if key == input.len() || end == UNSPELLED {
            return None;
        }
        from = end;
        let Some(start) = value_after(input, end) else {
            continue;
        };
        let (value, end) = value_from(input, start, steps, true, max_depth)?;
        let read = &input[start..end];
        if next_key(read, 0, label).0 != read.len() {
            return None;
        }
        if value.is_some() {
            // What stands before it tells its path, and that it is in the first value.
            let root = skip_ws(input, 0);
            let sound = key > root && is_json_to(&input[root..], key - root, max_depth);
            return value.filter(|_| sound);
        }
        from = end;
    }
}

/// Whether `value` is one root, and no key in it one of `names`. `whole`: its first bracket is closed by
/// its last byte and each one in between by its own kind, as whoever counted the brackets knows.
///
/// Where neither a name nor a backslash stands in it, no reading of it has such a key, be it repaired
/// or not, and its brackets alone tell that it is one root. Else a key may be spelled with escapes, or
/// the name may be text: then `value` has to be JSON, whose keys the search finds.
pub(crate) fn holds_none(value: &[u8], names: &[&[u8]], whole: bool, max_depth: usize) -> bool {
    if !begins_as_data(value) || !names.iter().all(|name| searchable(name)) {
        return false;
    }
    if spells_none(value, names) {
        return whole;
    }
    names
        .iter()
        .all(|name| next_key(value, 0, name).0 == value.len())
        && is_json(value, max_depth)
}

/// Whether a bracket is followed by what JSON has there and a string stands in the text, which a
/// bracket in prose does not show.
pub(crate) fn begins_as_data(value: &[u8]) -> bool {
    let Some(&open) = value.first() else {
        return false;
    };
    let first = value.get(skip_ws(value, 1)).copied().unwrap_or_default();
    let begins = match open {
        b'{' => first == b'"',
        b'[' => matches!(
            first,
            b'"' | b'{' | b'[' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n'
        ),
        _ => false,
    };
    begins && value.contains(&b'"')
}

/// Where a key ends whose escapes are damaged: only recovery tells what it spells.
const UNSPELLED: usize = usize::MAX;

/// Reads every value a key in `labels` names. `None`: another reader has to answer. Where every
/// repair is allowed that is told before the first value: whatever is damaged later is recovered
/// where it stands, or is no value to anyone.
fn reach<'a>(
    input: &'a [u8],
    labels: &AnyDepth,
    options: &AzaJsonParser,
    excerpts: &mut Excerpts<'a>,
    each: &mut impl FnMut(Reached<'_, 'a>),
) -> Option<()> {
    let labels = labels.labels.as_slice();
    if labels.is_empty() || !labels.iter().all(|(label, _)| searchable(label)) {
        return None;
    }
    let settles = options.repairs_all();
    let labelled = |name: &[u8]| labels.iter().position(|(label, _)| label == name);
    // One label needs no list of what comes next, and so no allocation.
    let mut next = if labels.len() == 1 {
        Vec::new()
    } else {
        alloc::vec![(0, 0); labels.len()]
    };
    let mut text = None;
    let mut matches = Vec::new();
    let mut from = 0;
    loop {
        let ((key, end), label) = if let [(label, _)] = labels {
            (next_key(input, from, label), 0)
        } else {
            let mut earliest = ((input.len(), input.len()), 0);
            for (i, pending) in next.iter_mut().enumerate() {
                if pending.0 <= from {
                    *pending = next_key(input, from, &labels[i].0);
                }
                if *pending < earliest.0 {
                    earliest = (*pending, i);
                }
            }
            earliest
        };
        if key == input.len() {
            return Some(());
        }
        from = key + 1;
        let known = end != UNSPELLED;
        let end = if known {
            end
        } else if !settles {
            return None;
        } else if let Some(close) = closing_quote(input, key + 1) {
            close + 1
        } else {
            continue;
        };
        let Some(start) = value_after(input, end) else {
            continue;
        };
        if start == input.len() {
            // A key at the very end has no value.
            if settles {
                continue;
            }
            return None;
        }
        matches.clear();
        let excerpt = if known {
            excerpts.read(start)
        } else {
            Excerpt::Damaged
        };
        let recovered = match excerpt {
            Excerpt::Value { at, end } => {
                matches.push((at, label));
                for (string, quote, name) in excerpts.strings(at) {
                    if let Some(label) = labelled(name)
                        && let Ok(Some(end)) = key_end(input, quote, name)
                        && value_after(input, end).is_some()
                    {
                        matches.push((string + 1, label));
                    }
                }
                from = end;
                None
            }
            Excerpt::Malformed if !settles => return None,
            Excerpt::Damaged | Excerpt::Malformed | Excerpt::MissingBoundary(_) => {
                let read = recover(input, key, excerpt, options, &mut text);
                let Some((doc, len)) = read else {
                    if settles {
                        continue;
                    }
                    return None;
                };
                // The first of these is the member itself.
                members(&doc, |key, value| {
                    if let Some(label) = labelled(doc.bytes(key)) {
                        matches.push((value, label));
                    }
                });
                matches.sort_unstable();
                if matches.is_empty() {
                    if settles {
                        continue;
                    }
                    return None;
                }
                // A value recovery reads no byte of must not be found again.
                from = from.max(key + len);
                Some(doc)
            }
        };
        each(Reached {
            key,
            end: from,
            recovered,
            matches: &matches,
            excerpts,
        });
    }
}

/// Hands `each` every key of the document with its value.
fn members(doc: &Doc, mut each: impl FnMut(usize, usize)) {
    let mut open = Vec::from([Doc::ROOT]);
    while let Some(at) = open.pop() {
        let object = match doc.kind(at) {
            Kind::Object => true,
            Kind::Array => false,
            _ => continue,
        };
        let mut child = at + 1;
        for _ in 0..doc.len(at) {
            if object {
                each(child, child + 1);
                child += 1;
            }
            open.push(child);
            child = doc.next(child);
        }
    }
}

/// Where the value of the key that ends before `end` starts; `None` when no colon follows it.
#[inline(always)]
fn value_after(input: &[u8], end: usize) -> Option<usize> {
    let colon = skip_ws(input, end);
    (input.get(colon) == Some(&b':')).then(|| skip_ws(input, colon + 1))
}

/// Between a key, its colon and its value stands one space or none, which needs no vector.
#[inline(always)]
fn skip_ws(input: &[u8], at: usize) -> usize {
    match input.get(at..at + 2) {
        Some(&[next, _]) if next > b' ' => return at,
        Some(&[b' ', next]) if next > b' ' => return at + 1,
        _ => {}
    }
    at + input
        .get(at..)
        .map_or(0, partial_json_repair_kernels::skip_ws)
}

/// [`string_end`] when the quote at `open` opens a string and is not inside one. The label is one that is
/// [`searchable`].
fn key_end(bytes: &[u8], open: usize, label: &[u8]) -> Result<Option<usize>, ()> {
    // Most quotes met open another word, which the bytes behind them tell first.
    let end = label_end::<false>(bytes, open, label);
    if end == Ok(None) {
        return end;
    }
    let slashes = bytes[..open]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    if slashes % 2 != 0 {
        return Ok(None);
    }
    end
}

/// Where the string opened at `open` ends when it spells `label`, escapes read. `Err`: an escape in
/// it is damaged.
#[inline]
pub(super) fn string_end(bytes: &[u8], open: usize, label: &[u8]) -> Result<Option<usize>, ()> {
    label_end::<true>(bytes, open, label)
}

/// [`string_end`]. `BACKSLASH`: the label may hold one, which the input then spells with two.
#[inline(always)]
fn label_end<const BACKSLASH: bool>(
    bytes: &[u8],
    open: usize,
    mut label: &[u8],
) -> Result<Option<usize>, ()> {
    let mut at = open + 1;
    // Every escape is longer than what it spells, so a string that ends where the label would is
    // the label itself or another word. Behind a backslash the quote may end nothing.
    let close = at + label.len();
    if bytes.get(close) == Some(&b'"') && bytes[close - 1] != b'\\' {
        let is = bytes[at..close] == *label && !(BACKSLASH && label.contains(&b'\\'));
        return Ok(is.then_some(close + 1));
    }
    while let Some((&first, rest)) = label.split_first() {
        match bytes.get(at) {
            Some(b'\\') => {
                let (ch, width) = crate::escapes::escape(bytes, at)?;
                let Some(rest) = label.strip_prefix(ch.encode_utf8(&mut [0; 4]).as_bytes()) else {
                    return Ok(None);
                };
                label = rest;
                at += width;
            }
            Some(&b) if b == first => {
                label = rest;
                at += 1;
            }
            _ => return Ok(None),
        }
    }
    Ok((bytes.get(at) == Some(&b'"')).then_some(at + 1))
}

/// The next string at or after `from` that spells `label`, as its opening quote and its end; both
/// the input's length when there is none. The end is [`UNSPELLED`] where a damaged escape hides
/// whether it does.
///
/// A quote counts only before the label's first byte or an escape, so text full of quotes and
/// escapes starts no comparison.
#[inline]
fn next_key(bytes: &[u8], mut from: usize, label: &[u8]) -> (usize, usize) {
    use sonic_simd::{Mask, Simd, u8x64};
    let first = label[0];
    while let Some(block) = bytes.get(from..from + 65) {
        // SAFETY: the two overlapping 64-byte loads fit in this 65-byte slice.
        let (head, next) = unsafe {
            (
                u8x64::from_slice_unaligned_unchecked(block),
                u8x64::from_slice_unaligned_unchecked(&block[1..]),
            )
        };
        let starts = next.eq(&u8x64::splat(first)) | next.eq(&u8x64::splat(b'\\'));
        let mut quotes = (head.eq(&u8x64::splat(b'"')) & starts).bitmask();
        while quotes != 0 {
            let at = from + quotes.trailing_zeros() as usize;
            if let Some(end) = key_end(bytes, at, label).unwrap_or(Some(UNSPELLED)) {
                return (at, end);
            }
            quotes &= quotes - 1;
        }
        from += 64;
    }
    for (offset, pair) in bytes[from..].windows(2).enumerate() {
        if pair[0] == b'"' && (pair[1] == first || pair[1] == b'\\') {
            let at = from + offset;
            if let Some(end) = key_end(bytes, at, label).unwrap_or(Some(UNSPELLED)) {
                return (at, end);
            }
        }
    }
    (bytes.len(), bytes.len())
}

#[cfg(test)]
mod tests {
    use alloc::{format, string::String, vec, vec::Vec};

    use crate::{
        AzaJsonParser, AzaJsonPathSegment as Segment, AzaJsonPathStep as Step, AzaJsonQueried,
    };

    /// What `..name` for each of `names` finds: each value as text and its path.
    fn found(input: &str, names: &[&'static str]) -> Vec<(String, Vec<Step<'static>>)> {
        let paths = names
            .iter()
            .map(|&name| vec![Segment::AnyDepth, Segment::Key(name.into())])
            .collect();
        let parser = AzaJsonParser::default().select(paths).expect("selector");
        let AzaJsonQueried::Tree(hits) = parser.query(input.as_bytes()) else {
            panic!("the search declined {input}");
        };
        hits.values()
            .enumerate()
            .map(|(at, value)| {
                let path = hits.path(at).iter().map(|step| step.clone().into_owned());
                (crate::to_string(&value).expect("writes"), path.collect())
            })
            .collect()
    }

    fn path(steps: &[&str]) -> Vec<Step<'static>> {
        steps
            .iter()
            .map(|step| match step.parse() {
                Ok(index) => Step::Index(index),
                Err(_) => Step::Key(String::from(*step).into()),
            })
            .collect()
    }

    /// The first window ends at another byte of the value each time: inside a key, an escape, a
    /// number, between a key and its colon, behind a comma.
    #[test]
    fn a_value_is_read_whole_wherever_its_window_ends() {
        let value = r#"{"k\n\u0065y" : [1.5e3, -20,true ,null,"a\"b\\"],"x":{"y":"é\ud83d\ude00", "x":[]},"n":12}"#;
        let clean = r#"{"k\ney":[1.5e3,-20,true,null,"a\"b\\"],"x":{"y":"é😀","x":[]},"n":12}"#;
        for pad in 900..1100 {
            let input = format!(
                r#"[{{"m":{{"pad":"{}","v":{value}}}}},{{"m":7}}]"#,
                "p".repeat(pad)
            );
            let want = format!(r#"{{"pad":"{}","v":{clean}}}"#, "p".repeat(pad));
            let got = found(&input, &["m", "y"]);
            assert_eq!(
                got,
                [
                    (want, path(&["0", "m"])),
                    ("\"é😀\"".into(), path(&["0", "m", "v", "x", "y"])),
                    ("7".into(), path(&["1", "m"])),
                ],
                "pad {pad}"
            );
        }
    }

    /// Records far apart and close together, so windows end, start anew and are shared.
    #[test]
    fn records_are_found_at_any_distance() {
        for gap in [0, 1, 63, 500, 1020, 1024, 3000] {
            let mut input = String::new();
            for n in 0..40 {
                let far = "z".repeat(gap * (n % 3));
                input += &format!("{{\"far\":\"{far}\",\"id\":{n},\"name\":\"n{n}\"}}\n");
            }
            let got = found(&input, &["id", "name"]);
            let want: Vec<_> = (0..40)
                .flat_map(|n| {
                    [
                        (format!("{n}"), path(&["id"])),
                        (format!("\"n{n}\""), path(&["name"])),
                    ]
                })
                .collect();
            assert_eq!(got, want, "gap {gap}");
        }
    }

    /// Each match is handed out as soon as it is read, so nothing found later takes the call back:
    /// where the text ends in a key, holds bytes that are no UTF-8, or spells a key with a broken
    /// escape, the others stand and the values are those recovery reads.
    #[test]
    fn nothing_met_later_takes_a_match_back() {
        let parser = AzaJsonParser::default()
            .select(vec![vec![Segment::AnyDepth, Segment::Key("v".into())]])
            .expect("selector");
        let ends: [(&[u8], &[&str]); 9] = [
            (b"", &[]),
            (br#",{"v":"#, &[]),
            (br#",{"v" : "#, &[]),
            (br#",{"v":}"#, &[]),
            (b",{\"v\":\"a\xffb\"},{\"v\":4}]", &["\"a?b\"", "4"]),
            (b",{\"v\":[1,,\"\xc3\"]},{\"v\":4}]", &["[1,\"?\"]", "4"]),
            (br#",{"\u00g6":3},{"v":4}]"#, &["4"]),
            (br#",{"\u00g6"#, &[]),
            (br#",{"w":"\u00g6"},{"v":[tru]}]"#, &["[\"tru\"]"]),
        ];
        for (end, more) in ends {
            let mut input = br#"[{"v":1},{"v":{"v":2}}"#.to_vec();
            input.extend(end);
            let mut got = Vec::new();
            let declined = parser.for_each_match(&input, |value| {
                got.push(crate::to_string(&value).expect("writes"));
            });
            assert!(declined.is_none());
            let mut want = vec!["1", r#"{"v":2}"#, "2"];
            want.extend(more);
            assert_eq!(got, want, "{}", String::from_utf8_lossy(&input));
        }
    }

    #[test]
    fn a_key_quote_cannot_end_the_previous_records_string() {
        for line in ["\n", "\r\n"] {
            for name in ["v", "other", "", " spaced"] {
                let input = format!("{{\"v\":\"cut{line}{{\"{name}\":2}}{line}{{\"v\":3}}");
                let got: Vec<_> = found(&input, &["v"]).into_iter().map(|hit| hit.0).collect();
                let mut expected = vec![r#""cut""#];
                if name == "v" {
                    expected.push("2");
                }
                expected.push("3");
                assert_eq!(got, expected, "{input:?}");
            }
        }
    }

    #[test]
    fn recovery_reads_only_the_records_that_decide_the_cut() {
        let unrelated = "{\"other\":1}\n".repeat(4096);
        let cut = "{\"v\":\"cut\n{\"v\":2}\n";
        let input = format!("{unrelated}{cut}{unrelated}{{\"v\":3}}");
        super::RECOVERY_BYTES.set(0);
        let values: Vec<_> = found(&input, &["v"]).into_iter().map(|hit| hit.0).collect();
        assert_eq!(values, [r#""cut""#, "2", "3"]);
        let bytes = super::RECOVERY_BYTES.get();
        assert!(bytes <= cut.len(), "validated {bytes} bytes for {cut:?}");
    }

    /// A damaged value is repaired alone, and what follows it keeps its own value and path.
    #[test]
    fn a_damaged_value_costs_no_other_match() {
        for (damaged, repaired) in [
            (r#"{a:1,'name':2}"#, r#"{"a":1,"name":2}"#),
            (r#"[1,,2]"#, "[1,2]"),
            ("[True,None]", "[true,null]"),
            ("{\"q\":\"a\"b\"}", r#"{"q":"a\"b"}"#),
            ("True", "true"),
        ] {
            let input = format!(r#"[{{"v":{damaged},"w":{{"name":3}}}},{{"v":4}}]"#);
            let got: Vec<_> = found(&input, &["v", "name"]);
            let first = (String::from(repaired), path(&["0", "v"]));
            assert_eq!(got[0], first, "{input}");
            let mut rest = vec![
                ("3".into(), path(&["0", "w", "name"])),
                ("4".into(), path(&["1", "v"])),
            ];
            if damaged.contains("name") {
                rest.insert(0, ("2".into(), path(&["0", "v", "name"])));
            }
            assert_eq!(got[1..], rest, "{input}");
        }
    }
}
