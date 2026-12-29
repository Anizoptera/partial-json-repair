//! Retain unchanged UTF-16 intervals with linear-space shortest-edit frontiers.

use crate::AzaJsonString;
use alloc::vec;
use alloc::vec::Vec;

pub(crate) type Edit = (usize, usize, Vec<u16>);
type Range = (usize, usize, usize, usize);

// Forward and reverse frontiers meet on a shortest path; each call releases its buffers before
// the explicit range stack descends. No edit-distance-sized history or host recursion is needed.
fn bisect(before: &[u16], after: &[u16], range: Range) -> Option<(usize, usize)> {
    let (a, end_a, b, end_b) = range;
    // Each u16 Vec is bounded by isize::MAX bytes, so both lengths and n + m + 1 fit isize.
    // Frontier indices use usize: their extra sentinel slots must not overflow signed addition.
    let n = (end_a - a) as isize;
    let m = (end_b - b) as isize;
    let depth = (n + m + 1) / 2;
    let offset = depth as usize + 1;
    let mut forward = vec![-1isize; offset * 2 + 1];
    let mut backward = vec![-1isize; offset * 2 + 1];
    forward[offset + 1] = 0;
    backward[offset + 1] = 0;
    let delta = n - m;
    let odd = delta % 2 != 0;
    for d in 0..=depth {
        for k in (-d..=d).step_by(2) {
            let at = offset.wrapping_add_signed(k);
            let mut x = if k == -d || (k != d && forward[at - 1] < forward[at + 1]) {
                forward[at + 1]
            } else {
                forward[at - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && before[a + x as usize] == after[b + y as usize] {
                x += 1;
                y += 1;
            }
            forward[at] = x;
            let reverse_k = delta - k;
            if odd && reverse_k > -d && reverse_k < d {
                let reverse = backward[offset.wrapping_add_signed(reverse_k)];
                if reverse >= 0 && x >= n - reverse {
                    return Some((a + x as usize, b + y as usize));
                }
            }
        }
        for k in (-d..=d).step_by(2) {
            let at = offset.wrapping_add_signed(k);
            let mut x = if k == -d || (k != d && backward[at - 1] < backward[at + 1]) {
                backward[at + 1]
            } else {
                backward[at - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && before[end_a - x as usize - 1] == after[end_b - y as usize - 1]
            {
                x += 1;
                y += 1;
            }
            backward[at] = x;
            let forward_k = delta - k;
            if !odd && forward_k >= -d && forward_k <= d {
                let crossed = forward[offset.wrapping_add_signed(forward_k)];
                if crossed >= 0 && crossed >= n - x {
                    return Some((a + crossed as usize, b + (crossed - forward_k) as usize));
                }
            }
        }
    }
    None
}

pub(crate) fn edits(old: &AzaJsonString<'_>, new: &AzaJsonString<'_>) -> Vec<Edit> {
    // Common streaming appends need only a borrowed prefix comparison and their new suffix.
    // Collect random-access units only when both unmatched sides contain content.
    let mut old_units = old.code_units().peekable();
    let mut new_units = new.code_units().peekable();
    let mut prefix = 0;
    while old_units.peek().is_some() && old_units.peek() == new_units.peek() {
        old_units.next();
        new_units.next();
        prefix += 1;
    }
    if old_units.peek().is_none() {
        let insert: Vec<_> = new_units.collect();
        return if insert.is_empty() {
            Vec::new()
        } else {
            vec![(prefix, 0, insert)]
        };
    }
    if new_units.peek().is_none() {
        return vec![(prefix, old_units.count(), Vec::new())];
    }
    let before: Vec<_> = old_units.collect();
    let after: Vec<_> = new_units.collect();
    let mut pending = vec![(0, before.len(), 0, after.len())];
    let mut result: Vec<Edit> = Vec::new();
    while let Some((mut a, mut end_a, mut b, mut end_b)) = pending.pop() {
        while a < end_a && b < end_b && before[a] == after[b] {
            a += 1;
            b += 1;
        }
        while a < end_a && b < end_b && before[end_a - 1] == after[end_b - 1] {
            end_a -= 1;
            end_b -= 1;
        }
        if a == end_a && b == end_b {
            continue;
        }
        if a != end_a
            && b != end_b
            && let Some((x, y)) = bisect(&before, &after, (a, end_a, b, end_b))
            && (x != a || y != b)
            && (x != end_a || y != end_b)
        {
            pending.push((x, end_a, y, end_b));
            pending.push((a, x, b, y));
            continue;
        }
        let start = prefix + a;
        if let Some((prior, removed, insert)) = result.last_mut()
            && *prior + *removed == start
        {
            *removed = prefix + end_a - *prior;
            insert.extend_from_slice(&after[b..end_b]);
        } else {
            result.push((start, end_a - a, after[b..end_b].to_vec()));
        }
    }
    result
}
