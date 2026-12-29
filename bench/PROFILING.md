# Profiles and clocks

Read before profiling, naming a hot frame, correlating profiles with host gaps, capturing native traces or archiving profiles; `bench/AGENTS.md` points here.

- Use a profiler before naming a hot frame. For Bun, start with `bun --cpu-prof`; timing alone shows
  cost, not cause.
  Before interpreting profile counts as CPU time, compare arithmetic and a native wait while measuring caller CPU use. If waiting collects samples with little CPU, report stack residence instead.
  Keep native trace output separate from observer JSON: their writes can share a line. Prove both
  channels with a small control before the full run; a line filter cannot separate writers.
  Prove the measured public call reaches the branch or allocation you plan to replace; a hot function does not establish that.
  Before tracing native message callbacks, prove one real message/pull on that runtime. Capture the port at registration: a host can invoke its listener without binding that port as `this`.
- Before correlating profiles with host gaps, bracket target events visible in both clocks at start and stop; count only samples inside the gap across the full uncertainty. Matching units or a trace's displayed start date do not prove its event-clock origin. For Node on macOS, qualify CPU-profile and native-trace clocks separately against a blocking control; process.hrtime alone does not establish a common origin. Test timestamps already captured directly against the control before adding clock helpers or offset conversions.
  Before expanding a native capture, require a small exported control to identify the caller thread and the events needed to distinguish the proposed causes. Save raw events and control brackets before validation, including on failure. A successful recorder, target exit or helper-thread samples do not prove caller-thread coverage; file-write markers qualify only a recorder that captures those writes.
  Bound capture, finalization, export and output storage before starting; a recording time limit does not bound the other phases. Start with the target process and required events. Expand scope only when a bounded control proves it supplies missing evidence.
  Stop a method when its coverage control fails. Retry only when a specific change predicts a different control result; repeated quiet calls or a longer recording cannot explain an uncaptured pause.
  For Unix workerd captures, drain with SIGTERM before Miniflare disposal; forced shutdown skips Perfetto flush. Keep high-volume async activity in separate JSONL alongside native GC tracing to avoid overwriting caller packets. Decode with full sorting and reject decoder errors or packet loss before interpreting missing events.
- Compare archived profiles against the original profile filenames: macOS tar can hide AppleDouble entries that Python lists. Require successful payload verification before deleting originals.
