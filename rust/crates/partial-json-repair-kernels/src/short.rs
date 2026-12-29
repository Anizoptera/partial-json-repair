//! Text of a few bytes, such as one token of a model's reply, held in one register. The routines for
//! any length spend several times what the bytes themselves cost.

/// The longest text one register takes.
const SHORT: usize = 16;

/// `bytes` with zeros behind them; `None` past sixteen.
#[must_use]
#[inline]
pub fn short(bytes: &[u8]) -> Option<[u8; SHORT]> {
    let len = bytes.len();
    // The two halves overlap, and hold the same where they do.
    let word = if let (Some(first), Some(last)) = (bytes.first_chunk(), bytes.last_chunk()) {
        if len > SHORT {
            return None;
        }
        u128::from(u64::from_le_bytes(*first))
            | u128::from(u64::from_le_bytes(*last)) << (8 * (len - 8))
    } else if let (Some(first), Some(last)) = (bytes.first_chunk(), bytes.last_chunk()) {
        u128::from(u32::from_le_bytes(*first))
            | u128::from(u32::from_le_bytes(*last)) << (8 * (len - 4))
    } else {
        let at = |i: usize| bytes.get(i).map_or(0, |&byte| u128::from(byte) << (8 * i));
        at(0) | at(1) | at(2)
    };
    Some(word.to_le_bytes())
}

/// Moves `text[from..to]` down to `at`.
#[inline]
pub fn move_down(text: &mut [u8], from: usize, to: usize, at: usize) {
    let (Some(source), true) = (text.get(from..to), at < from) else {
        return;
    };
    let len = source.len();
    if let (Some(&first), Some(&last)) = (source.first_chunk::<8>(), source.last_chunk::<8>())
        && len <= SHORT
    {
        text[at..at + 8].copy_from_slice(&first);
        text[at + len - 8..at + len].copy_from_slice(&last);
    } else if len < 8 {
        for i in 0..len {
            text[at + i] = text[from + i];
        }
    } else {
        text.copy_within(from..to, at);
    }
}

#[cfg(test)]
mod tests {
    use super::{SHORT, move_down, short};
    use std::vec::Vec;

    #[test]
    fn short_text_is_taken_and_moved_at_every_length() {
        let text: Vec<u8> = (1..=40).collect();
        for len in 0..=24 {
            let word = short(&text[..len]);
            assert_eq!(word.is_some(), len <= SHORT, "{len}");
            if let Some(word) = word {
                assert_eq!(word[..len], text[..len], "{len}");
                assert!(word[len..].iter().all(|&byte| byte == 0), "{len}");
            }
            for by in 1..=9 {
                let (mut moved, mut plain) = (text.clone(), text.clone());
                move_down(&mut moved, 10, 10 + len, 10 - by);
                plain.copy_within(10..10 + len, 10 - by);
                assert_eq!(moved, plain, "{len} {by}");
            }
        }
    }
}
