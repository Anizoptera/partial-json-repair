// SPDX-License-Identifier: Apache-2.0

/**
 * Why a benchmark figure is missing or cannot be trusted: one vocabulary for every report that
 * shows timed readers (the explorer's Throughput tab, its Rust costs tab). Both describe the same
 * thing, a reader on an input that yields no comparable figure, so each kind is named and
 * explained once here and each report picks the kinds its instrument can tell apart: the
 * throughput audit knows which inputs a reader is built for and which results differ, while the
 * cost cache knows which answer check ran. A second word list per report lets one case read as two
 * different facts in two reports.
 *
 * Every word states a fact a stranger can check, never a verdict on a library: a reader handed an
 * input it is not built for did nothing wrong, and a speed input on which readers built for it
 * disagree lacks common ground, which is the benchmark's defect (`rust/docs/conformance.md`).
 *
 * Order is harm order: broken instruments and unexplained differences first, then figures that are
 * merely absent or differ, then inputs outside a reader's job and checked results.
 *
 * `short` is the one word a dense view prints where the label cannot fit (a matrix cell); the
 * view still offers `label` and `why` on hover, so the short word only has to tell kinds apart.
 */
export const VERDICTS = {
  "call failed": {
    tone: "warn",
    short: "failed",
    label: "Call failed",
    why: "The configured call returned no answer, and the reader's record declares no such limit. The cell's hover shows the error the library reported, where the runner kept it. (Where the record declares the input unsupported, Throughput shows not supported instead.)",
  },
  unexplained: {
    tone: "bad",
    short: "unexplained",
    label: "Missing or incomplete rate",
    why: "Some observations lack an accepted rate. Check the runner output before drawing a conclusion.",
  },
  "answer differs": {
    tone: "bad",
    short: "differs",
    label: "Answer differs from the source",
    why: "The answer differed from the source reference, and the reader's record declares no such difference. The cell's hover shows where it first departs (path, source value, the reader's value); check the input and reference before attributing it to the reader. (Where the record declares the input unsupported, Throughput shows not supported instead.)",
  },
  "prefix differs": {
    tone: "bad",
    short: "prefix",
    label: "Intermediate answer differs",
    why: "The final value matched, but a scheduled read missed or changed the source prefix. No comparable live rate. The cell's hover names the first read that departed (and, where the runner can tell, the path, source value and the reader's value) or the scheduled read that never came.",
  },
  "broken check": {
    tone: "bad",
    short: "broken check",
    label: "Broken answer check",
    why: "The call returned a result that its recorded checker did not examine successfully. This is a benchmark defect, not evidence that the library cannot serve this input. No performance comparison is justified.",
  },
  "incomplete read": {
    tone: "warn",
    short: "incomplete",
    label: "Incomplete read",
    why: "The call did not establish coverage of the whole root required by this job.",
  },
  unusable: {
    tone: "bad",
    short: "unusable",
    label: "Unusable observation",
    why: "The recorded call or repeated observations failed their checks. This cache does not retain a more specific cause.",
  },
  duplicate: {
    tone: "bad",
    short: "twice",
    label: "Emitted twice",
    why: "Emitted twice in one run: neither rate can be trusted.",
  },
  "no evidence": {
    tone: "warn",
    short: "no token",
    label: "Missing answer evidence",
    why: "No return token was recorded for this call.",
  },
  "different result": {
    tone: "warn",
    short: "different result",
    label: "Different result",
    why: "The reader is built for this input but returns another value than the source's, so its time is not for the same work. Each line says what it returns.",
  },
  "not run": {
    tone: "warn",
    short: "not timed",
    label: "Not timed yet",
    why: "The reader could serve this input but the runner never timed it: open coverage.",
  },
  "not supported": {
    tone: "",
    short: "not supported",
    label: "Not supported",
    why: "The input is outside the job this reader is built for (another dialect, several records, a damage it does not repair). Each line says what it does with it.",
  },
  unverified: {
    tone: "warn",
    short: "unverified",
    label: "Answer not verified",
    why: "The observation lacks a check for the promised result. Matching counts cannot prove content or order. A final root cannot prove earlier views.",
  },
  checked: {
    tone: "ok",
    short: "checked",
    label: "Answer checked",
    why: "The recorded source or whole-root check passed for this configured call and input.",
  },
} as const;

export type Verdict = keyof typeof VERDICTS;

/**
 * How a report colours a verdict: `bad` for a broken instrument or an unexplained difference, `warn`
 * for a figure that is missing, unchecked or for different work, `ok` for a checked answer, none for
 * an input outside the reader's job (not a problem). Keyed by label for views that hold only the rendered text.
 */
export const TONE_BY_LABEL: ReadonlyMap<string, string> = new Map(
  Object.values(VERDICTS).map(({ label, tone }) => [label, tone]),
);

/**
 * The tone of a cell that shows a verdict, alone or leading a sentence (`label: detail`, as the
 * cost tab prints it); undefined when the text holds no verdict.
 */
export function toneOf(text: unknown): string | undefined {
  if (typeof text !== "string") return undefined;
  const exact = TONE_BY_LABEL.get(text);
  if (exact !== undefined) return exact;
  for (const [label, tone] of TONE_BY_LABEL) if (text.startsWith(label + ":")) return tone;
  return undefined;
}

/** Harm rank of a verdict, for listing: lower is worse for a caller. */
export const harmOf = (verdict: Verdict): number => Object.keys(VERDICTS).indexOf(verdict);
