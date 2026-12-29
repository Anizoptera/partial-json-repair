//! Keep replay placement separate from the parser observations it must preserve.

pub(super) fn resume<Output: Send>(run: impl FnOnce() -> Output + Send) -> Output {
    // WASI has no std thread spawning; it still exercises every paused operation and Send bound.
    #[cfg(target_family = "wasm")]
    return run();

    // Move the actual paused operations, not a reconstructed input, across the native thread seam.
    #[cfg(not(target_family = "wasm"))]
    std::thread::scope(|scope| {
        scope
            .spawn(run)
            .join()
            .unwrap_or_else(|_| unreachable!("a stepped verb never panics"))
    })
}
