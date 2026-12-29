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
