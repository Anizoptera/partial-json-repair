/**
 * Every rival crate in the bench is judged on every job it can do: `insn.ts` fails when a crate has
 * no subject on a row's rival list and no written reason here why it cannot serve that job.
 *
 * Why: rivals were listed per row by hand, so a crate added for one row was never tried on the
 * others; sonic-rs sat off the `many` rows while leading them 3.18x. Default is "can": a strict
 * parser serves any whole-input job by parsing then walking its tree, which is what its callers do,
 * so the only way out is a reason naming the capability the crate lacks for that job's exact input
 * and delivery (`rust/bench/AGENTS.md`, apples to apples). A reason is a claim: "no streaming API"
 * is checkable in the crate's docs; "slow" or "not worth it" is never a reason. Before writing or
 * keeping a "no X support" reason, read the crate's `[features]` in its `Cargo.toml` and `rg` its
 * source for X: an optional feature the bench never enabled is a capability, so enable it and add
 * the subject. Why: "jiter: no serde support" stood while jiter's `serde` feature existed, and hid
 * its 1.64x lead on `typed-reply:transcript/1024`.
 */

import { originOf, READERS, subjectOf } from "../../bench/prior-art/inspection-scope";
import { jobSubject } from "./candidates";
import { buildVariant } from "./jobs";

/** Rival crates measured in process; a new crate dependency adds its line in the same change. */
export const CRATES = ["sonic-rs", "simd-json", "serde_json", "jiter", "struson"] as const;

/** C and C++ rivals linked in process (`native/shim.cpp`): their subjects follow the same
 * `<crate>-<job>` naming, but they join `CRATES` (and its every-job check) only when every job has
 * a subject or a reason. */
export const NATIVE_CRATES = ["yyjson", "simdjson"] as const;

export const each = (subjects: string[], cases: string[]) =>
  subjects.flatMap((s) => cases.map((c) => `${s}:${c}`));

// Keep the build on every case. A different case running the same adapter
// cannot exercise the missing input, even when both builds exist.
const workloads: Record<string, [string[], string[]]> = {
  "arbitrary-precision": [["ours-exact"], ["file/canada", "floats/4096"]],
  "utf8-lossy": [["ours"], ["lossy/32768"]],
};
export const featureRows = () =>
  Object.entries(workloads).flatMap(([build, [subjects, inputs]]) =>
    each(
      subjects.map((subject) => subject + "+" + build),
      inputs,
    ),
  );

// Check the independent obligations before a filter, cache or job export can hide a missing row.
export async function checkSchedule(rows: string[], rivals: Record<string, string[]>) {
  const manifest = Bun.TOML.parse(
    await Bun.file(new URL("./Cargo.toml", import.meta.url)).text(),
  ) as {
    features?: Record<string, string[]>;
  };
  const features = Object.keys(manifest.features ?? {}).filter((key) => key.startsWith("feat-"));
  // A build name survives a detached Cargo forwarding edge. Our parser reads both
  // jobs without a feature. Only the rivals need one.
  for (const build of Object.keys(workloads)) {
    const enabled = manifest.features?.["feat-" + build];
    const upstream = build.replaceAll("-", "_");
    const required = ["sonic-rs/" + upstream];
    if (build === "arbitrary-precision") required.push("serde_json/" + upstream);
    for (const edge of required)
      if (enabled?.includes(edge) !== true)
        throw new Error(
          `feat-${build} must enable ${edge} in rust/bench/Cargo.toml. The build label alone cannot select that setting.`,
        );
  }
  const requireBuild = (row: string) => {
    const variant = buildVariant(row);
    if (variant && !features.includes("feat-" + variant))
      throw new Error(`No rust/bench/Cargo.toml feature for ${row}. Check the variant in insn.ts.`);
    return variant;
  };
  const scheduled = new Set(rows);
  for (const row of rows) requireBuild(row);
  const subjects = new Set(rows.map((row) => subjectOf(row)));
  const jobs = new Set([...subjects].map((id) => jobSubject(id)));
  const missing = [
    ...features.filter((key) => !Object.hasOwn(workloads, key.slice("feat-".length))),
    ...featureRows().filter((row) => !scheduled.has(row)),
    ...Object.keys(rivals).filter((job) => !jobs.has(job)),
    ...READERS.filter(
      (r) => r.runner === "rust" && originOf(r.id) !== undefined && !subjects.has(r.id),
    ).map((r) => r.id),
  ];
  if (missing.length > 0)
    throw new Error(
      `Missing instruction rows for ${missing.join(", ")}. Schedule each declared job, build and direct copy in insn.ts before comparing.`,
    );
  return requireBuild;
}

const STREAMED = [
  "ours-stream",
  "ours-text-stream",
  "ours-view",
  "ours-open-view",
  "ours-fragments",
  "ours-selected-stream",
  "ours-read-view",
  "ours-change-view",
  "ours-schema-view",
  "ours-schema-change",
];
const DAMAGED = ["ours-malformed", "ours-typed-recover", "ours-repair", "ours-reported"];

/** Jobs a crate cannot do, each group with the missing capability. */
const CANNOT: Record<string, { jobs: string[]; why: string }[]> = Object.fromEntries(
  CRATES.map((crate) => [
    crate,
    [
      {
        jobs: STREAMED,
        why: "no incremental reader yielding a value or view per chunk: a reparse per delta is another delivery (`STREAMS` lists those rivals by tool)",
      },
      {
        jobs: DAMAGED,
        why: "strict parser: on damaged input it measures its refusal (`rust/bench/AGENTS.md`, recovering rivals only)",
      },
      ...(crate === "serde_json"
        ? [
            {
              jobs: ["ours-exact"],
              why: "exact numbers need its `arbitrary_precision` feature, which Cargo unifies into every serde_json subject in the bench, changing what they all measure",
            },
          ]
        : []),
      ...(crate === "simd-json"
        ? [
            {
              jobs: ["ours-exact"],
              why: "no raw or exact number mode: numbers parse to i64, u64 or f64",
            },
            {
              jobs: ["ours-str", "ours-typed-struct-str"],
              why: "no unchecked entry: `serde::from_str(&mut str)` wraps `Deserializer::from_slice`, which validates UTF-8 in stage 1 (simd-json `src/serde.rs`)",
            },
          ]
        : []),
      ...(crate === "jiter"
        ? [
            {
              jobs: ["ours-exact"],
              why: "Rust API parses floats to f64; its lossless float mode exists only in the Python bindings",
            },
            {
              jobs: ["ours-str", "ours-typed-struct-str"],
              why: "no unchecked entry: `JsonValue::parse` takes `&[u8]` and `string_decoder::to_str` runs `from_utf8` on every non-ASCII string",
            },
            {
              jobs: ["ours-typed-tree"],
              why: "no Deserializer from its JsonValue: its `serde` feature deserialises from bytes only (`jiter::from_slice`, jiter `src/serde.rs`)",
            },
            { jobs: ["ours-merge"], why: "no serialiser to write the merged object back" },
          ]
        : []),
      ...(crate === "struson"
        ? [
            {
              jobs: ["ours-str", "ours-typed-struct-str"],
              why: "no unchecked entry: `JsonStreamReader` reads bytes through `io::Read` and decodes UTF-8 itself",
            },
          ]
        : []),
      ...(crate === "jiter"
        ? [
            {
              jobs: [
                "ours-write",
                "ours-write-only",
                "ours-write-pretty-only",
                "ours-write-sorted",
              ],
              why: "no serialiser: jiter 0.19 has no writer (no `Serializer` or `to_string` in its source)",
            },
          ]
        : []),
      ...(crate === "jiter" || crate === "struson"
        ? [
            {
              jobs: ["read", "push", "clone", "change", "build", "look-up", "items", "members"].map(
                (job) => `ours-edit-${job}`,
              ),
              why:
                crate === "jiter"
                  ? "no keyed read or insert: `JsonValue` holds an object as a shared list of pairs"
                  : "no value type: struson reads and writes tokens",
            },
          ]
        : []),
    ],
  ]),
);

/** Calls that cost less because they leave out work their row asks for. Each reason is read in the
 * source of the rival or of the timed call, and holds for the rows named alone. */
const LESS: { row: RegExp; rival: RegExp; why: string }[] = [
  {
    row: /^ours-skip:file\/jiter-unicode_dense$/u,
    rival: /^(?:jiter|serde_json)-skip:/u,
    why: "passes over a string without checking its UTF-8",
  },
  {
    row: /^ours-reader:/u,
    rival: /^serde_json-many:/u,
    why: "reads bytes it already holds, no `io::Read`",
  },
  {
    row: /^ours-(?:sel-)?opt-resolve:/u,
    rival: /^(?:yyjson|simdjson|sonic-rs)/u,
    why: "resolves no repeated name: its document keeps every member",
  },
  {
    row: /^ours-sel-opt-locations:/u,
    rival: /^(?:yyjson|simdjson)/u,
    why: "returns no location in the source",
  },
  {
    row: /^ours-unbounded:deep\//u,
    rival: /^deser-incomplete-/u,
    why: "returns the first 127 levels as a success",
  },
  {
    row: /^ours-many:(?:lossy|damage-jsonl-record)\//u,
    rival: /^(?:sonic-rs|simdjson|serde_json)-many:/u,
    why: "reads no record behind the first damaged one",
  },
  {
    row: /^ours-skip-frequent:/u,
    rival: /^(?!(?:jaq|qj|succinctly)-)/u,
    why: "leaves nothing out: the names to skip stay in its document",
  },
];

/** What a cheaper rival leaves out on this row, if anything is known. */
export const doesLess = (spec: string, rival: string): string | undefined =>
  LESS.find((known) => known.row.test(spec) && known.rival.test(rival))?.why;

/** Each (crate, job) pair with no subject on the job's rival list and no reason above. */
export function uncovered(rivals: Record<string, string[]>): string[] {
  const missing: string[] = [];
  for (const crate of CRATES)
    for (const [job, list] of Object.entries(rivals)) {
      if (list.some((rival) => rival === crate || rival.startsWith(`${crate}-`))) continue;
      // A crate whose delivery kind differs from ours on a lazy or partial row is judged on that
      // row's `-text` twin, where every competitor writes the same text (insn.ts `LAZY_RIVAL`).
      if (rivals[`${job}-text`]?.some((rival) => rival.startsWith(`${crate}-`)) === true) continue;
      if (CANNOT[crate]?.some((group) => group.jobs.includes(job)) === true) continue;
      missing.push(`${crate} on ${job}`);
    }
  return missing;
}
