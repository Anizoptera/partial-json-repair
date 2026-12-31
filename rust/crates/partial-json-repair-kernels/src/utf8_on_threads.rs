//! [`utf8_text`](crate::utf8_text) for text so long that one core reading it all is what a caller with
//! several cores waits for.

use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The least text one thread checks at a time: starting one takes longer than checking a tenth of it.
const PART: usize = 1 << 20;

/// `bytes` as text when it is valid UTF-8, checked on up to `threads` threads, the calling one among
/// them.
#[must_use]
pub fn utf8_text_on_threads(bytes: &[u8], threads: NonZeroUsize) -> Option<&str> {
    // Parts are handed out as threads get free, since cores are not all equally fast.
    let part = PART.max(bytes.len() / threads.get().saturating_mul(4));
    in_parts(bytes, threads, part)
}

#[allow(unsafe_code, reason = "every part was checked just before")]
fn in_parts(bytes: &[u8], threads: NonZeroUsize, part: usize) -> Option<&str> {
    if threads.get() == 1 || bytes.len() <= part {
        return crate::utf8_text(bytes);
    }
    let count = bytes.len().div_ceil(part);
    let (taken, valid) = (AtomicUsize::new(0), AtomicBool::new(true));
    let work = || {
        while valid.load(Ordering::Relaxed) {
            let nth = taken.fetch_add(1, Ordering::Relaxed);
            if nth >= count {
                return;
            }
            let own = start(bytes, nth * part)..start(bytes, (nth + 1) * part);
            if crate::utf8_text(&bytes[own]).is_none() {
                valid.store(false, Ordering::Relaxed);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads.get().min(count) {
            scope.spawn(work);
        }
        work();
    });
    // SAFETY: the parts cover all of `bytes` in order, as each ends where `start` puts the next one, and
    // each is UTF-8 by itself: a thread leaves none out unless one was found invalid. Joining the threads
    // makes what they stored visible here. UTF-8 behind UTF-8 is UTF-8.
    valid
        .into_inner()
        .then(|| unsafe { core::str::from_utf8_unchecked(bytes) })
}

/// Where the part about `at` starts: behind the bytes that continue a character. No more than three do,
/// and none at the start of the text, where the first part has to see them.
fn start(bytes: &[u8], at: usize) -> usize {
    if at == 0 {
        return 0;
    }
    let rest = bytes.get(at..).unwrap_or_default();
    let continues = rest.iter().take(3).take_while(|&&byte| byte & 0xC0 == 0x80);
    bytes.len().min(at + continues.count())
}

#[cfg(test)]
mod tests {
    use super::{NonZeroUsize, in_parts};
    use crate::tests::thinned;
    use alloc::vec::Vec;

    #[test]
    fn a_text_in_parts_is_checked_as_a_whole() {
        let three = NonZeroUsize::new(3).unwrap();
        let text = "aé日😀\n".repeat(5);
        for part in thinned(1..text.len() + 2, 13) {
            assert_eq!(in_parts(text.as_bytes(), three, part), Some(&*text));
            for at in thinned(0..text.len(), 11) {
                for wrong in [b'a', 0x80, 0xE6, 0xFF] {
                    let mut bytes: Vec<u8> = text.as_bytes().into();
                    bytes[at] = wrong;
                    let whole = core::str::from_utf8(&bytes).ok();
                    assert_eq!(
                        in_parts(&bytes, three, part),
                        whole,
                        "{at} in parts of {part}"
                    );
                }
            }
        }
    }
}
