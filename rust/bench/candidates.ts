import { originOf, subjectOf } from "../../bench/prior-art/inspection-scope";
import { type Verdict, VERDICTS } from "../../bench/prior-art/verdicts";
import { jobSubject, outputOf } from "./floors";
export { jobSubject };

// Counters keep the timed result live. Replay decides what it delivered.
export interface Observation {
  adapter?: string | undefined;
  recovery?: { leaves: number | null; exact: boolean | null } | undefined;
  insn: number;
  bytes?: number | undefined;
  deliveredBy?: string | undefined;
  parts?: readonly string[] | undefined;
  wholeSkip?: boolean | undefined;
  sourceMatch?: boolean | "prefixes" | undefined;
  ok?: boolean | undefined;
  answer?: number | undefined;
  spread?: number | undefined;
  initialSpread?: number | undefined;
}

export const AMBIGUOUS_LOW = 0.001;
export const VOLATILE = 0.005;

// A single count carries no uncertainty estimate. Keep it visible without
// letting it set a reference or choose which implementation to work on.
function stableSpread({ spread }: Observation) {
  return spread !== undefined && spread >= 0 && spread <= VOLATILE ? spread : Infinity;
}

export function qualifiedCost(spec: string, value: Observation) {
  return stableSpread(value) !== Infinity && checkedJob(spec, value) !== undefined;
}

// A delivery-checked cost needs repeats even far from the base. For a diagnostic copy or focused call the new
// median may bring A into the noise band. Revisit only such pairs, once.
export function* repeatBatches(
  specs: readonly string[],
  get: (spec: string, side: "A" | "B") => Observation | undefined,
  focused: boolean,
) {
  const close = (a: Observation, b: Observation) => {
    const off = Math.abs(b.insn / a.insn - 1);
    return off >= AMBIGUOUS_LOW && off <= 0.03;
  };
  type Job = { spec: string; side: "A" | "B" };
  const first: Job[] = [];
  const revisit: Job[] = [];
  for (const spec of specs) {
    const b = get(spec, "B");
    if (!b) continue;
    const a = get(spec, "A");
    const paired = a !== undefined && close(a, b);
    const verified = checkedJob(spec, b) !== undefined;
    const repeatB =
      b.spread === undefined && (paired || focused || verified || originOf(spec) !== undefined);
    if (a && a.spread === undefined && (paired || repeatB || verified))
      (paired || verified ? first : revisit).push({ spec, side: "A" });
    if (repeatB) first.push({ spec, side: "B" });
  }
  if (first.length > 0) yield first;
  const second = revisit.filter(({ spec }) => {
    const a = get(spec, "A");
    const b = get(spec, "B");
    return a !== undefined && b !== undefined && close(a, b);
  });
  if (second.length > 0) yield second;
  // Only an unstable initial panel needs more calls. Keep the decision
  // bounded across restarts even if the second panel is noisier.
  const unstable: Job[] = [];
  for (const spec of specs) {
    for (const side of ["A", "B"] as const) {
      const sample = get(spec, side);
      if (
        sample?.ok === true &&
        sample.sourceMatch !== false &&
        sample.initialSpread === undefined &&
        sample.spread !== undefined &&
        sample.spread > VOLATILE
      )
        unstable.push({ spec, side });
    }
  }
  if (unstable.length > 0) yield unstable;
}

// A byte length changes with escaping. Only a replay against the same
// target can clear that difference. Count jobs still owe the exact count.
export function returnsText(spec: string) {
  const output = outputOf(spec);
  return output === "text" || (output === "matches" && subjectOf(spec).endsWith("-text"));
}

export function checkedText(spec: string, value: Observation) {
  return returnsText(spec) && value.sourceMatch === true ? checkedJob(spec, value) : undefined;
}

// Only the revision that produced a legacy cost can establish what its
// token meant. A different token on today's build is a separate question.
export function replayedText(
  spec: string,
  prior: { commit: string; adapter?: string | undefined; answer?: number | undefined },
  revision: string,
  replay: Observation | undefined,
) {
  if (
    !replay ||
    revision !== prior.commit ||
    prior.adapter === undefined ||
    prior.adapter !== replay.adapter ||
    prior.answer !== replay.answer
  )
    return undefined;
  return checkedText(spec, replay);
}

export function sameAnswer(
  prior: { answer?: number | undefined; textJob?: string | undefined },
  spec: string,
  current: Observation,
) {
  return prior.textJob === undefined
    ? !returnsText(spec) && prior.answer === current.answer
    : prior.textJob === checkedJob(spec, current);
}

// The standalone consumer has its own function names but owes the same answer.
export function comparableRuns(
  a: Observation,
  b: Observation,
  mode: "revision" | "lean",
  spec: string,
) {
  return (
    a.ok === true &&
    b.ok === true &&
    a.insn > 0 &&
    b.insn > 0 &&
    Number.isFinite(a.insn) &&
    Number.isFinite(b.insn) &&
    a.wholeSkip !== false &&
    b.wholeSkip !== false &&
    a.sourceMatch !== false &&
    b.sourceMatch !== false &&
    a.bytes === b.bytes &&
    sameParts(a, b) &&
    (mode === "lean" ||
      a.adapter === undefined ||
      b.adapter === undefined ||
      a.adapter === b.adapter) &&
    (mode !== "lean" || (a.answer !== undefined && b.answer !== undefined)) &&
    sameAnswer({ answer: a.answer, textJob: checkedText(spec, a) }, spec, b)
  );
}

// Repeats and both legs of a counter subtraction must describe the same call.
type Delivery = Pick<
  Observation,
  | "answer"
  | "bytes"
  | "wholeSkip"
  | "sourceMatch"
  | "deliveredBy"
  | "recovery"
  | "parts"
  | "adapter"
>;
const sameParts = (a: Delivery, b: Delivery) =>
  a.parts?.length === b.parts?.length &&
  (a.parts === undefined || a.parts.every((part, i) => part === b.parts?.[i]));
export function sameObservation(a: Delivery, b: Delivery) {
  return (
    a.adapter === b.adapter &&
    a.answer === b.answer &&
    a.recovery?.leaves === b.recovery?.leaves &&
    a.recovery?.exact === b.recovery?.exact &&
    a.bytes === b.bytes &&
    a.wholeSkip === b.wholeSkip &&
    a.sourceMatch === b.sourceMatch &&
    sameParts(a, b) &&
    a.deliveredBy === b.deliveredBy
  );
}

// Selection and provenance are independent. The extended suite can put
// upstream first, and a copy still omits public dispatch and fallback.
export function instructionCall(spec: string) {
  const name = subjectOf(spec);
  if (originOf(name)) return { side: "ours", role: "isolated copy" } as const;
  if (name.startsWith("proto-")) return { side: "ours", role: "prototype" } as const;
  if (name === "ours" || name.startsWith("ours-") || /^get(?:-stop)?(?:-text)?$/u.test(name))
    return { side: "ours", role: "package call" } as const;
  return { side: "rival", role: "external call" } as const;
}

export function assess(
  row: {
    spec: string;
    ours: number;
    current: Observation;
    rival: number | undefined;
    refused: boolean;
    disputed: boolean;
  },
  floor: number | undefined,
  weight: number,
) {
  const outcome = row.refused ? "failed" : row.disputed ? "disputed" : "observed";
  // A contradicted denominator cannot order work. Keep the measurement
  // visible without substituting a peer cost or mixing bytes with calls.
  const model = (() => {
    if (outcome !== "observed") return "unchecked";
    if (floor === undefined) return "missing";
    if (
      !Number.isFinite(floor) ||
      floor <= 0 ||
      !Number.isFinite(row.ours) ||
      row.ours <= 0 ||
      (row.rival !== undefined && (!Number.isFinite(row.rival) || row.rival <= 0))
    )
      return "invalid";
    return Math.min(row.ours, row.rival ?? Infinity) < floor ? "undercut" : "usable";
  })();
  const score =
    model === "usable" && floor !== undefined && qualifiedCost(row.spec, row.current)
      ? weight * (row.ours / floor)
      : undefined;
  const potential = score === undefined || floor === undefined ? undefined : 1 - floor / row.ours;
  return { role: instructionCall(row.spec).role, outcome, model, score, potential };
}

// Each certificate is scoped to the delivery the binary actually checked. A scalar
// count, reader name or nonzero return alone cannot certify any output.
export function checkedJob(spec: string, value: Observation) {
  if (
    resultOf(spec, value).verdict !== "checked" ||
    value.ok !== true ||
    value.bytes === undefined ||
    !Number.isSafeInteger(value.bytes) ||
    value.bytes <= 0 ||
    // The Rust check understands both a success token and a trimmed span.
    value.answer === undefined ||
    !Number.isSafeInteger(value.answer) ||
    value.answer <= 0 ||
    !Number.isFinite(value.insn) ||
    value.insn <= 0
  )
    return undefined;
  // Retain build flags, case and chunking. Only the implementation name varies.
  const call = subjectOf(spec);
  const subject = jobSubject(call);
  let job: string;
  if (subject.endsWith("-skip") !== (value.wholeSkip === true)) return undefined;
  if (value.wholeSkip === true) job = "whole-root skip";
  else if (value.sourceMatch === "prefixes") job = subject;
  else if (value.sourceMatch !== true) return undefined;
  else if (["ours-repair", "llm_json-repair", "jsonrepair-rs"].includes(subject))
    job = "repaired text";
  else if (["ours", "llm_json-loads"].includes(subject) || subject.endsWith("-parse"))
    job = "recovered tree";
  else job = subject;
  return job + spec.slice(call.length) + " (" + value.bytes + " bytes)";
}

export function reduction(
  baseline: FieldEntry,
  alternative: FieldEntry,
  revisions?: readonly [string, string],
) {
  // Two builds of one revision cannot prove a replacement saved work.
  if (revisions) {
    if (
      baseline.name !== alternative.name ||
      !revisions[0] ||
      !revisions[1] ||
      revisions[0] === revisions[1] ||
      !comparableRuns(baseline.value, alternative.value, "revision", baseline.name)
    )
      return undefined;
  } else if (baseline.name === alternative.name) return undefined;
  if (baseline.reason !== undefined || alternative.reason !== undefined) return undefined;
  const { value: from } = baseline;
  const { value: to } = alternative;
  const noise = comparisonNoise(baseline.name, from, alternative.name, to);
  if (typeof noise !== "number") return undefined;
  const saving = 1 - to.insn / from.insn;
  if (saving <= Math.max(AMBIGUOUS_LOW, 3 * noise)) return undefined;
  const label = revisions ? "Proven actual reduction" : "Proven possible reduction";
  return { label, saving };
}

export interface FieldEntry {
  name: string;
  value: Observation;
  reason?: string | undefined;
}

// A cached `ok` combines execution and answer checks. Prefer the retained
// facts, and keep an unrepresentable checker result distinct from refusal. The words come from the
// shared verdict vocabulary (`bench/prior-art/verdicts.ts`), so this tab and Throughput never name
// one case differently; callers decide on `verdict`, never on the label text.
export function resultOf(
  spec: string,
  value: Observation,
): { verdict: Verdict; label: string; detail: string } {
  // Old view profiles only checked the final value. Reloading one must
  // not grant prefix evidence or transfer it to a different operation.
  const views = subjectOf(spec).endsWith("-view");
  const checked = views
    ? value.sourceMatch === "prefixes"
    : value.sourceMatch !== "prefixes" &&
      (value.sourceMatch === true || value.recovery?.exact === true || value.wholeSkip === true);
  const verdict: Verdict =
    value.answer === 0
      ? "call failed"
      : value.answer === undefined
        ? "no evidence"
        : value.recovery?.leaves === null
          ? "broken check"
          : value.sourceMatch === false || value.recovery?.exact === false
            ? "answer differs"
            : value.wholeSkip === false
              ? "incomplete read"
              : value.ok === false
                ? "unusable"
                : checked
                  ? "checked"
                  : "unverified";
  return { verdict, label: VERDICTS[verdict].label, detail: VERDICTS[verdict].why };
}

// Keep build, chunk plan and input when grouping our calls. Shared job names
// cannot certify either delivery or the cost of choosing a reader at runtime.
export function observedCalls(
  rows: readonly {
    spec: string;
    current: Observation;
    refused: boolean;
    disputed: boolean;
  }[],
) {
  const groups = new Map<string, (typeof rows)[number][]>();
  for (const row of rows) {
    if (instructionCall(row.spec).side !== "ours") continue;
    const key = jobSubject(row.spec);
    const calls = groups.get(key) ?? [];
    calls.push(row);
    groups.set(key, calls);
  }
  const lines: string[] = [];
  for (const [job, calls] of groups) {
    if (calls.length < 2) continue;
    // oxlint-disable-next-line unicorn/no-array-sort -- each group owns its array
    calls.sort((a, b) => a.current.insn - b.current.insn || a.spec.localeCompare(b.spec));
    const costs = calls.map(
      ({ spec, current, refused, disputed }) =>
        `${spec} ${current.insn > 0 ? current.insn.toFixed(2) : "no usable cost"}${refused ? " failed" : disputed ? " disputed" : ""}`,
    );
    lines.push(
      `Our calls for ${job}, observed insn/call, grouped by name only: ${costs.join(" | ")}`,
    );
  }
  return lines;
}

export function checkedReport(rows: Parameters<typeof checkedFields>[0]) {
  const lines: string[] = [];
  const byCost = (a: FieldEntry, b: FieldEntry) =>
    a.value.insn - b.value.insn || a.name.localeCompare(b.name);
  for (const [job, field] of checkedFields(rows)) {
    // Both arrays are private to this report. Print every measured entry, including ties.
    // oxlint-disable-next-line unicorn/no-array-sort -- compiler target lacks toSorted
    const ours = [...field.ours.values()].sort(byCost);
    // oxlint-disable-next-line unicorn/no-array-sort -- compiler target lacks toSorted
    const rivals = [...field.rivals.values()].sort(byCost);
    const list = (side: FieldEntry[]) =>
      side.map(({ name, value }) => name + " " + value.insn.toFixed(2)).join(", ") || "unmeasured";
    lines.push(
      `${job} · observed instructions/call · ours [${list(ours)}] · rivals [${list(rivals)}]`,
    );
    const best = ours[0],
      rival = rivals[0];
    if (!best || !rival) continue;
    const saving = reduction(best, rival);
    if (saving !== undefined)
      lines.push(
        `${saving.label} (${instructionCall(best.name).role}, instructions/call) ${best.name} ${best.value.insn.toFixed(2)} → ${rival.name} ${rival.value.insn.toFixed(2)} · ${(saving.saving * 100).toFixed(2)}%`,
      );
  }
  return lines;
}

// Rank only the measured members of this job. A measured minimum across calls
// says nothing about a dispatcher that would have to choose before seeing the costs.
export function checkedFields(
  rows: readonly {
    spec: string;
    current: Observation;
    entries: readonly FieldEntry[];
    disputed?: boolean;
  }[],
) {
  const fields = new Map<
    string,
    { ours: Map<string, FieldEntry>; rivals: Map<string, FieldEntry> }
  >();
  for (const row of rows) {
    if (row.disputed === true || stableSpread(row.current) === Infinity) continue;
    const job = checkedJob(row.spec, row.current);
    if (job === undefined) continue;
    const entries = [
      { name: row.spec, value: row.current },
      ...row.entries.filter(
        (peer) =>
          peer.reason === undefined && !exclusion(row.spec, row.current, peer.name, peer.value),
      ),
    ];
    // Separate complete calls from isolated ones even when the external
    // comparator is shared. Each implementation appears once per job.
    const rivals: FieldEntry[] = [];
    const ours = new Map<string, FieldEntry[]>();
    for (const entry of entries) {
      const { side, role } = instructionCall(entry.name);
      if (side === "rival") rivals.push(entry);
      else {
        const calls = ours.get(role) ?? [];
        calls.push(entry);
        ours.set(role, calls);
      }
    }
    if (ours.size === 0) ours.set(instructionCall(row.spec).role, []);
    for (const [role, calls] of ours) {
      const key = role + " · " + job;
      const field = fields.get(key) ?? {
        ours: new Map<string, FieldEntry>(),
        rivals: new Map<string, FieldEntry>(),
      };
      for (const entry of calls) field.ours.set(entry.name, entry);
      for (const rival of rivals) field.rivals.set(rival.name, rival);
      fields.set(key, field);
    }
  }
  return fields;
}

// A pair either supplies the uncertainty used for savings or explains its exclusion.
function comparisonNoise(spec: string, subject: Observation, name: string, value: Observation) {
  const job = checkedJob(spec, subject);
  if (job === undefined || job !== checkedJob(name, value)) return "same delivery not established";
  const noise = Math.hypot(stableSpread(subject), stableSpread(value));
  return noise <= VOLATILE ? noise : "missing or unstable repeats";
}

function exclusion(spec: string, subject: Observation, name: string, value: Observation) {
  const result = comparisonNoise(spec, subject, name, value);
  return typeof result === "number" ? undefined : result;
}

// Old exports can contain a ratio computed before the delivery checks.
// Retain the observation, but never let a stored ratio bypass today's comparison.
export function peerRatio(
  spec: string,
  row: {
    disputed: boolean;
    current: Observation;
    entries: readonly FieldEntry[];
  },
) {
  if (row.disputed) return undefined;
  let cost = Infinity;
  for (const { name, value, reason } of row.entries) {
    if (reason === undefined && exclusion(spec, row.current, name, value) === undefined)
      cost = Math.min(cost, value.insn);
  }
  return Number.isFinite(cost) ? row.current.insn / cost : undefined;
}

// The rows where a rival that answered costs less, the widest gap first. A peer whose answer is not
// shown to be the same is listed with that reason: left out, a gap of seven times stood in no report.
// One that `doesLess` knows is no target, so the cheapest of the others stands beside it: alone, it
// would hide a rival that does the whole job for less.
export function cheaperPeers(
  rows: readonly { spec: string; current: Observation; entries: readonly FieldEntry[] }[],
  doesLess: (spec: string, name: string) => string | undefined = () => undefined,
) {
  return rows
    .flatMap(({ spec, current, entries }) => {
      const cheaper = entries
        .filter(
          ({ value }) =>
            value.ok !== false &&
            value.sourceMatch !== false &&
            value.insn > 0 &&
            value.insn < current.insn,
        )
        .toSorted((a, b) => a.value.insn - b.value.insn);
      const whole = cheaper.findIndex(({ name }) => doesLess(spec, name) === undefined);
      return cheaper
        .filter((_, at) => at === 0 || at === whole)
        .map(({ name, value, reason }) => {
          const less = doesLess(spec, name);
          return {
            spec,
            times: current.insn / value.insn,
            name,
            reason: less === undefined ? reason : `does less: ${less}`,
          };
        });
    })
    .toSorted((a, b) => b.times - a.times);
}

export function candidates<T extends Observation>(
  spec: string,
  subject: T,
  peers: readonly string[],
  read: (name: string) => T,
  answer: "records" | "count" | "unchecked",
  currentLeaves?: (name: string) => number | null,
) {
  const invalid = (value: T) =>
    value.ok === false ||
    !Number.isFinite(value.insn) ||
    value.insn <= 0 ||
    (answer !== "unchecked" && !Number.isSafeInteger(value.answer));
  const refused = invalid(subject);
  const source = originOf(spec)?.[1];
  const prior = { answer: subject.answer, textJob: checkedText(spec, subject) };
  const entries = peers.map((name) => {
    const value = read(name);
    const mismatch =
      answer !== "unchecked" && value.answer !== subject.answer && !sameAnswer(prior, name, value);
    const fewer = answer === "records" && (value.answer ?? 0) < (subject.answer ?? 0);
    // A clean tree has its own reference. On damage either side can lose data.
    // Rejoin after reading the cache so a parser edit can reverse this comparison.
    const recovery = value.recovery;
    const ours = recovery?.exact === null ? currentLeaves?.(name) : undefined;
    const different = recovery?.exact === null && (ours == null || recovery.leaves !== ours);
    const result = resultOf(name, value);
    const compare = () => {
      if (result.verdict !== "checked" && result.verdict !== "unverified")
        return result.label + ": " + result.detail;
      if (subject.sourceMatch === false) return "source mismatch";
      if (!Number.isFinite(value.insn) || value.insn <= 0)
        return "Unusable instruction count: counter difference is not positive";
      if (answer !== "unchecked" && !Number.isSafeInteger(value.answer))
        return "Missing answer count for this job";
      if (refused) return "subject failed";
      if (value.bytes !== subject.bytes) return "different input size or unit";
      // Counted scalars say what is missing, so they come before a delivery nobody has shown.
      if (different)
        return `scalars recovered ${recovery?.leaves} vs current whole input ${ours ?? "unavailable"}`;
      if (
        (subject.sourceMatch === true || value.sourceMatch === true) &&
        checkedJob(spec, subject) !== checkedJob(name, value)
      )
        return "same delivery not established";
      if (
        (subject.wholeSkip !== undefined || value.wholeSkip !== undefined) &&
        !(subject.wholeSkip === true && value.wholeSkip === true)
      )
        return "whole-root coverage unverified";
      if (mismatch) return `answers ${value.answer} vs ${subject.answer}`;
      return exclusion(spec, subject, name, value);
    };
    return {
      name,
      value,
      result,
      reason: compare(),
      conflict:
        !refused &&
        !invalid(value) &&
        (result.verdict === "answer differs" || different || (mismatch && !fewer)),
      origin:
        source !== undefined &&
        (name === source ||
          name.startsWith(source + "-") ||
          name.startsWith(source + ":") ||
          name.startsWith(source + "+")),
    };
  });
  // Keep the entire field. Selecting a minimum first hides dissenting answers and slower origins.
  // oxlint-disable-next-line unicorn/no-array-sort -- fresh array, toSorted exceeds the compiler target.
  entries.sort(
    (a, b) =>
      Number(a.reason !== undefined) - Number(b.reason !== undefined) ||
      a.value.insn - b.value.insn ||
      a.name.localeCompare(b.name),
  );
  const eligible = entries.filter((entry) => entry.reason === undefined);
  const conflict = entries.some((entry) => entry.conflict);
  // Only an independent check can clear this call when a peer disagrees.
  // Another matching peer alone would just turn correctness into a vote.
  const disputed =
    subject.wholeSkip === false ||
    subject.sourceMatch === false ||
    subject.recovery?.exact === false ||
    (conflict && checkedJob(spec, subject) === undefined);
  return {
    entries,
    refused,
    conflict,
    disputed,
    cheapest: eligible[0],
    origin: eligible.find((entry) => entry.origin),
  };
}
