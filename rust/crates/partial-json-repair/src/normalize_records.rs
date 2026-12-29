//! Convert records to entry arrays with the same observable ordering as JavaScript callers.

use crate::{AzaJson, AzaJsonDocument, AzaJsonObject, AzaJsonString};
use alloc::vec::Vec;

pub(super) fn entries(object: &AzaJsonObject<'_>) -> AzaJsonDocument<'static> {
    // Rank once per key; reparsing inside the comparator would repeat work on long names.
    // The excluded maximum index ranks non-index keys last, with source positions breaking ties.
    let mut members: Vec<_> = object
        .members()
        .enumerate()
        .map(|(position, entry)| ((array_index(&entry.0).unwrap_or(u32::MAX), position), entry))
        .collect();
    members.sort_unstable_by_key(|(order, _)| *order);
    AzaJsonDocument::array_of(members.into_iter().map(|(_, (key, value))| {
        AzaJsonDocument::array([AzaJson::String(key.lend()), value]).into_owned()
    }))
}

fn array_index(key: &AzaJsonString<'_>) -> Option<u32> {
    let mut units = key.code_units();
    let first = units.next()?;
    if first == u16::from(b'0') {
        return units.next().is_none().then_some(0);
    }
    if !(u16::from(b'1')..=u16::from(b'9')).contains(&first) {
        return None;
    }
    let mut number = u32::from(first - u16::from(b'0'));
    for unit in units {
        if !(u16::from(b'0')..=u16::from(b'9')).contains(&unit) {
            return None;
        }
        number = number
            .checked_mul(10)?
            .checked_add(u32::from(unit - u16::from(b'0')))?;
    }
    (number != u32::MAX).then_some(number)
}
