/// Instructions and cycles this process has retired so far (macOS `proc_pid_rusage`).
/// Why in-process: `/usr/bin/time -l` counts the whole process, so loading the case (open, read,
/// UTF-8 check, page faults) entered every row. Two runs' difference cancels it only when it costs the
/// same in both, and on a 2 GB case with a few calls any variance in that load (cached or not, memory
/// pressure) divided by two calls read as tens of instructions per byte.
#[cfg(target_os = "macos")]
pub(super) fn rusage() -> (u64, u64) {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    let pid = i32::try_from(std::process::id()).unwrap_or(0);
    // SAFETY: for RUSAGE_INFO_V4 the call writes one `rusage_info_v4` into the buffer, which we own
    // and which lives across the call; on failure it writes nothing and we keep the zeroed value.
    let ok =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast()) } == 0;
    // SAFETY: zero-initialised plain integers are a valid `rusage_info_v4`, written or not.
    let info = unsafe { info.assume_init() };
    if ok {
        (info.ri_instructions, info.ri_cycles)
    } else {
        (0, 0)
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn rusage() -> (u64, u64) {
    (0, 0)
}

/// Instructions and cycles of one call of `run`, whatever else the machine does meanwhile.
///
/// An interruption adds the system's instructions to the count and never takes any away. In a long loop some
/// are always in it, and how many follows the load of the machine: two counts of one build then differ by more
/// than most changes do. A batch of well under a millisecond mostly has none, so the least of many batches is
/// the cost of the call itself. What reading the counters costs is taken off the same way.
pub(super) fn least(mut run: impl FnMut()) -> Option<(f64, f64)> {
    /// Long enough that what is left of the reading's own cost is lost in it, short enough to stay whole.
    const BATCH: u64 = 1 << 20;
    let mut count = |calls: u64| {
        let first = rusage();
        for _ in 0..calls {
            run();
        }
        let last = rusage();
        (last.0 - first.0, last.1 - first.1)
    };
    let mut fewest = |calls: u64, rounds: u32, span: std::time::Duration| {
        let start = std::time::Instant::now();
        let mut least = count(calls);
        for _ in 1..rounds {
            let (instructions, cycles) = count(calls);
            least = (least.0.min(instructions), least.1.min(cycles));
            if start.elapsed() > span {
                break;
            }
        }
        least
    };
    let span = std::time::Duration::from_millis(200);
    let reading = fewest(0, 400, span);
    let one = fewest(1, 8, span).0.checked_sub(reading.0)?;
    let calls = (BATCH / one.max(1)).max(1);
    let batch = fewest(calls, 400, span);
    let each = |all: u64, reading: u64| all.saturating_sub(reading) as f64 / calls as f64;
    (batch.0 > 0).then(|| (each(batch.0, reading.0), each(batch.1, reading.1)))
}
