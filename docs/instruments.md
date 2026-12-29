# Instruments that lie

Tool results here can read as success while saying nothing. Read this before reading tool output, searching, inspecting recovered values, composing packed probes or capturing a check log.

- Before runtime probes or value inspection, read `test/AGENTS.md#inspecting-recovered-values` for signatures, typed results and host-printing traps.
- Before composing packed consumer probes, read `docs/gate-steps.md#consumer-checks` for generated-program setup and completion checks.
- Discover an existing file's exact path with `rg --files` or an opened artifact BEFORE reading it; discovery and guessed reads must never share a call. Never derive paths from feature names: a failed read remains uninspected. For generated outputs, use the producing step's printed or returned path, never a guessed layout.
- Count before narrowing or truncating search output. Search generated JSONL separately by stable
  IDs or fields; truncated output proves nothing.
- Treat a truncated tool result as unread, including every member of a combined read and every cut you make yourself (`cut -c`, `head`, `rg -o '.{0,N}'`): a plan line keeps its `Next` step and its measured results at its END, so a cut line hides exactly the part that decides the next act. Reacquire
  named files in bounded ranges before making claims; budget both `functions.exec` output and its
  nested command output, including metadata. Before combining reads, measure their byte lengths;
  paragraph-length rows defeat line-count estimates. Read unknown output one member per call.
  Do not rerun a large batch unchanged.
  Capture commit/check output in a task-owned log. **On red, keep it and read each `--- <step>` block
  above the last line (which names only the step) before any rerun; never `tail` and delete it.**
- `rg` recurses by default; `-r` means replacement and can corrupt displayed evidence.
- Search possible binary files with `rg --binary` or `grep --binary-files=binary`. Check `type grep`
  first because agent shells may wrap it. Write control characters as escapes. See
  `corpus/AGENTS.md` before corpus searches.
- **Asking what a recorded ANSWER holds (a member, a repair kind, a span)? No tracked file has it: `corpus/*.jsonl` hold inputs only, and the contract is recorded at run time.** Search `bun scripts/corpus/record.ts --out $TMPDIR/<name>` output, or read the canonical writers (`scripts/corpus/observe.ts`, Rust `write_canonical`). An `rg` over the banks returns empty for every answer field, which reads as absence.

- Use `&&` or `set -e` for dependent shell steps, then require the nested command's zero exit status before dependent work. An outer tool can finish while its command still returns a session ID: wait for that command to exit. Tools can return failure without throwing. A pipe reports its last command unless `pipefail` is active.
- Run optional probes separately; `|| true` can clear an earlier failure in the same list.
