import { sameObservation } from "./candidates";

// Price the per-feed cost on dense punctuation and prose. The standard
// schedule covers 4096. Share the other sizes with the fast comparison.
export const fixedFeedRows = ["ours-stream", "ours-view"].flatMap((job) =>
  ["transcript/32768", "ladder/65536"].flatMap((input) =>
    [4, 16, 64, 256, 1024].map((size) => `${job}:${input}@${size}`),
  ),
);

type Sample = Parameters<typeof sameObservation>[0] & {
  calls: number;
  ok: boolean;
  retired: number;
  cycles: number;
};

// The pilot checks the clock per call. Subtract only loops with identical stop conditions.
export async function exactPair<T extends Sample>(
  run: (limit?: number) => Promise<T>,
  prior?: number,
) {
  const pilot = prior === undefined ? await run() : undefined;
  const pairCalls = prior ?? pilot?.calls;
  if (pairCalls === undefined || pairCalls <= 0)
    throw new Error("No calibration calls. Check the profile loop before counting.");
  const short = await run(pairCalls);
  const long = await run(3 * pairCalls);
  const calls = long.calls - short.calls;
  if (short.calls !== pairCalls || long.calls !== 3 * pairCalls)
    throw new Error("Profile ignored PJR_PROFILE_CALLS. Use exact call counts on both legs.");
  return {
    pairCalls,
    short,
    long,
    calls,
    insn: (long.retired - short.retired) / calls,
    cyc: (long.cycles - short.cycles) / calls,
    ok:
      (!pilot || (pilot.ok && sameObservation(pilot, short))) &&
      short.ok &&
      long.ok &&
      sameObservation(short, long),
  };
}

// The benchmark owns both adapters and input generation. Only our side depends
// on the recovery crate. Both revisions use the pins loaded by the current runner.
export function measurementKeys(tree: string, settings: string, pins: string, scores: string) {
  const ours = new Bun.CryptoHasher("sha256");
  const rival = new Bun.CryptoHasher("sha256");
  for (const hash of [ours, rival]) hash.update(settings).update("\0").update(pins);
  for (const entry of tree.split("\0")) {
    const path = entry.slice(entry.indexOf("\t") + 1);
    if (!path || path === scores || path.endsWith(".md") || path.endsWith(".ts")) continue;
    ours.update("\0").update(entry);
    if (!path.startsWith("rust/crates/")) rival.update("\0").update(entry);
  }
  return { ours: ours.digest("hex"), rival: rival.digest("hex") };
}

// Only stdout carries a result. Diagnostic messages and host counters on stderr
// must never supply a missing field, even when they quote a previous result.
export function profile(stdout: string, row: string, feed?: number) {
  const data = JSON.parse(stdout) as Record<string, unknown> | null;
  if (
    data === null ||
    typeof data.subject !== "string" ||
    typeof data.case !== "string" ||
    data.subject + ":" + data.case !== row
  ) {
    throw new Error(
      `${row}: profile belongs to another subject or input. Check the launched binary.`,
    );
  }
  const count = (key: string) => {
    const n = data[key];
    if (n === undefined) return undefined;
    if (typeof n !== "number" || !Number.isSafeInteger(n) || n < 0)
      throw new Error(`${row}: invalid ${key} in profile output`);
    return n;
  };
  if (feed !== undefined && count("feed") !== feed)
    throw new Error(
      `${row}: expected ${feed}-byte feeds. Pass the size to rust-lean and check its feed field.`,
    );
  const calls = count("calls");
  const cost = (key: string) => {
    const n = data[key];
    if (n === undefined) return undefined;
    if (typeof n !== "number" || !Number.isFinite(n) || n <= 0)
      throw new Error(`${row}: invalid ${key} in profile output`);
    return n;
  };
  const [insn, cycles] = [cost("insn"), cost("cycles")];
  const loopInsn = count("loopInsn");
  const loopCycles = count("loopCycles");
  const leaves = data.leaves === null ? null : count("leaves");
  const answer = count("answer");
  if (feed !== undefined) {
    if (answer === undefined || answer === 0 || data.ok !== true)
      throw new Error(
        `${row}: missing or failed answer. Replay rust-lean answer before comparing.`,
      );
    if ((loopInsn ?? 0) === 0 || (loopCycles ?? 0) === 0)
      throw new Error(`${row}: missing loop counters. Check proc_pid_rusage on the counting host.`);
  }
  const parts = data.parts;
  const adapter = data.adapter;
  if (adapter !== undefined && (typeof adapter !== "string" || !adapter.trim()))
    throw new Error(row + ": invalid adapter identity from the profile binary");
  if (
    parts !== undefined &&
    (!Array.isArray(parts) ||
      parts.length === 0 ||
      !parts.every((name): name is string => typeof name === "string" && name.length > 0))
  )
    throw new Error(row + ": expected ordered solo subjects for the mixed call");
  if (
    calls === undefined ||
    calls === 0 ||
    (loopInsn === undefined) !== (loopCycles === undefined) ||
    (insn === undefined) !== (cycles === undefined) ||
    (leaves === undefined) !== (data.exact === undefined) ||
    (leaves !== undefined && answer === undefined) ||
    (data.ok !== undefined && typeof data.ok !== "boolean") ||
    (answer === undefined) !== (data.ok === undefined) ||
    (data.exact != null && typeof data.exact !== "boolean") ||
    (data.wholeSkip !== undefined && typeof data.wholeSkip !== "boolean") ||
    (data.sourceMatch !== undefined &&
      data.sourceMatch !== "prefixes" &&
      typeof data.sourceMatch !== "boolean")
  ) {
    throw new Error(
      `${row}: incomplete profile. Check counters and answer evidence in the benchmark binary.`,
    );
  }
  return {
    calls,
    adapter,
    loopInsn,
    loopCycles,
    // One call, as the least of many short batches (`PJR_LEAST`).
    least: insn === undefined || cycles === undefined ? undefined : { insn, cycles },
    recovery: leaves === undefined ? undefined : { leaves, exact: data.exact ?? null },
    answer,
    bytes: count("bytes"),
    nanos: count("nanos"),
    allocs: count("allocs"),
    allocated: count("allocated"),
    mispredicts: count("loopMispredicts"),
    // Older and timing-only subjects have no answer. They remain diagnostic.
    ok: data.ok !== false && answer !== 0 && data.exact !== false && leaves !== null,
    deliveredBy: typeof data.deliveredBy === "string" ? data.deliveredBy : undefined,
    wholeSkip: data.wholeSkip,
    sourceMatch: data.sourceMatch,
    parts,
  } as const;
}
