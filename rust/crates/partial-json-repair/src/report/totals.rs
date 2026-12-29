//! Count repairs without retaining an event for every damaged spelling.

use super::AzaJsonRepairKind;
use alloc::vec::Vec;

pub(crate) fn add_kind(counts: &mut Vec<(AzaJsonRepairKind, usize)>, kind: AzaJsonRepairKind) {
    match counts.binary_search_by_key(&kind.as_str(), |(key, _)| key.as_str()) {
        Ok(index) => counts[index].1 += 1,
        Err(index) => counts.insert(index, (kind, 1)),
    }
}

pub(crate) fn confidence_from_counts(counts: &[(AzaJsonRepairKind, usize)]) -> f64 {
    // Group the actual table weights, not another list of penalty classes. Event order must not
    // require an unbounded history or make a capped report more certain than an uncapped one.
    let mut penalties: Vec<(f64, usize)> = Vec::new();
    for &(kind, count) in counts {
        let penalty = kind.penalty();
        if penalty == 0.0 || count == 0 {
            continue;
        }
        match penalties.binary_search_by(|(key, _)| key.total_cmp(&penalty)) {
            Ok(index) => penalties[index].1 += count,
            Err(index) => penalties.insert(index, (penalty, count)),
        }
    }
    penalties.into_iter().fold(1.0, |score, (penalty, count)| {
        score * integer_power(1.0 - penalty, count)
    })
}

fn integer_power(mut factor: f64, mut count: usize) -> f64 {
    // Match the TypeScript multiplication order without a platform math library or a linear replay.
    let mut product = 1.0;
    while count != 0 {
        if count & 1 != 0 {
            product *= factor;
        }
        count >>= 1;
        if count != 0 {
            factor *= factor;
        }
    }
    product
}
