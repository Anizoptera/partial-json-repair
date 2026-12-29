#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Compare both banks through the binding with one setting varied at a time. Derive cases
 * from OPTION_KINDS and DEFAULT_OPTIONS.recover. Cuts and deletions use defaults only.
 * Then replay the recorded profiles through the crate for observations outside the binding.
 * Neither pass tests every combination or proves which implementation a caller reaches.
 * Check the effective settings and caller result before interpreting any difference.
 *
 * Rust runs through the native library over Bun FFI, the carrier callers load, built here by the
 * pinned toolchain; the library path comes from Cargo's own artifact messages, never a guessed path.
 *
 * Usage: bun scripts/rust/parity.ts [--only <id>...]
 */

import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { DANGEROUS_KEY_POLICIES } from "../../src/kinds";
import { DEFAULT_OPTIONS, OPTION_KINDS } from "../../src/options";
import { loadBunFfi } from "../../rust/js-adapters/src/bun-ffi";
import { OPTIONS_WITHOUT_WIRE_FIELD } from "../../rust/js-adapters/src/engine-configuration";
import {
  RECOVER_BITS,
  FIXED_BY_BINDING,
} from "../../rust/js-adapters/src/engine-options.generated";
import { observeCase } from "../corpus/observe";
import type { Case } from "../corpus/observe";
import type { CorpusOptions } from "../corpus/profile";
import { observeEngine } from "./wasm-corpus";

const root = join(import.meta.dir, "..", "..");

/** Builds the native library and returns its path, as Cargo reports it. */
const buildLibrary = (): string => {
  const built = spawnSync(
    "bun",
    [
      join(root, "scripts/rust/cargo.ts"),
      "build",
      "--release",
      "-p",
      "partial-json-repair-native",
      "--message-format=json-render-diagnostics",
    ],
    {
      cwd: join(root, "rust"),
      encoding: "utf8",
      maxBuffer: 1 << 28,
      stdio: ["ignore", "pipe", "inherit"],
    },
  );
  if (built.status !== 0)
    throw new Error(`native library build failed (exit ${String(built.status)})`);
  for (const line of built.stdout.split("\n")) {
    if (!line.startsWith("{")) continue;
    const message = JSON.parse(line) as {
      reason?: string;
      target?: { name?: string; kind?: string[] };
      filenames?: string[];
    };
    const file = message.filenames?.[0];
    if (
      message.reason === "compiler-artifact" &&
      message.target?.kind?.includes("cdylib") === true &&
      file !== undefined
    )
      return file;
  }
  throw new Error("Cargo reported no cdylib artifact for partial-json-repair-native");
};

type Variant = { readonly label: string; readonly options: CorpusOptions };

/**
 * Representative single-setting variants, derived by kind. Feature options take their
 * corpus spelling (`CorpusOptions`), the one form both observers read; the `satisfies` on that table
 * fails the build when a feature is added without one.
 */
const variants = (): Variant[] => {
  const out: Variant[] = [{ label: "defaults", options: {} }];
  const features = {
    diagnostics: [true, "all"],
    locations: [true],
    safeText: [true],
    select: [[["a"]]],
    skip: [[["a"]]],
  } as const satisfies Record<
    {
      [K in keyof typeof OPTION_KINDS]: (typeof OPTION_KINDS)[K] extends "feature" ? K : never;
    }[keyof typeof OPTION_KINDS],
    readonly unknown[]
  >;
  for (const [name, kind] of Object.entries(OPTION_KINDS)) {
    const values: readonly unknown[] =
      kind === "boolean"
        ? [DEFAULT_OPTIONS[name as keyof typeof DEFAULT_OPTIONS] !== true]
        : kind === "limit"
          ? [1]
          : kind === "policy"
            ? Object.keys(DANGEROUS_KEY_POLICIES).filter(
                (value) => value !== DEFAULT_OPTIONS.onDangerousKey,
              )
            : kind === "string-array"
              ? [["a"]]
              : kind === "cut-suffix"
                ? ["…"]
                : kind === "feature"
                  ? features[name as keyof typeof features]
                  : [];
    for (const value of values)
      out.push({ label: `${name}=${JSON.stringify(value)}`, options: { [name]: value } });
  }
  for (const [repair, on] of Object.entries(DEFAULT_OPTIONS.recover))
    out.push({
      label: `recover.${repair}=${String(!on)}`,
      options: { recover: { [repair]: !on } },
    });
  return out;
};

/**
 * Both input banks, every row: a schema or `normalize` row still has the verbs the binding carries,
 * and the surfaces only TypeScript can be asked for are counted and printed (`uncompared`).
 */
const inputs = (only: ReadonlySet<string>): Case[] =>
  ["corpus/corpus.jsonl", "corpus/seeds.jsonl"].flatMap((bank) => {
    const prefix = bank.includes("seeds") ? "s" : "c";
    return readFileSync(join(root, bank), "utf8")
      .trimEnd()
      .split("\n")
      .map((line, index) =>
        Object.assign(JSON.parse(line) as Case, {
          id: `${prefix}${String(index + 1)}`,
        }),
      )
      .filter((row) => only.size === 0 || only.has(row.id));
  });

// Each seed is also run cut after each code point (a stream cut anywhere) and with
// each code point dropped (one damaged byte anywhere), under defaults only, because
// those are the inputs callers send most and the variant matrix multiplies the cost.
/**
 * A text's code points. The one unit every cut here uses: a cut never splits a surrogate pair, and
 * grapheme clusters would hide a cause that is one code point of a cluster.
 */
// oxlint-disable-next-line typescript/no-misused-spread -- code points are the intended unit (above).
const codePoints = (text: string): string[] => [...text];

/**
 * Both answers from just before their first differing character: a fixed-length prefix hid every
 * difference past it (an outcome field at the end of a long match list).
 */
const around = (ts: string, rust: string): string => {
  let at = 0;
  while (at < ts.length && ts[at] === rust[at]) at++;
  const from = Math.max(0, at - 60);
  const cut = (text: string): string => `${from > 0 ? "…" : ""}${text.slice(from, from + 200)}`;
  return `      ts   ${cut(ts)}\n      rust ${cut(rust)}`;
};

const corners = (rows: readonly Case[]): Case[] =>
  rows.flatMap((row) => {
    // Seeds only (ids `s<n>`): a seed is a short hand-written case, so its corners cost about n
    // parses of n code points. Corpus rows reach 100 000 code points, where the same cut-and-drop
    // pass is quadratic (about 2.5e10 code points parsed) and adds no input shape a seed lacks.
    if (!row.id.startsWith("s") || row.text === undefined || row.chunks !== undefined) return [];
    const points = codePoints(row.text);
    return points.flatMap((_, at) => [
      { id: `${row.id}~cut${String(at)}`, text: points.slice(0, at).join("") },
      {
        id: `${row.id}~drop${String(at)}`,
        text: [...points.slice(0, at), ...points.slice(at + 1)].join(""),
      },
    ]);
  });

// One static page per run, overwritten each time (bounded: one file), at a path printed on exit.
// Per differing group: its minimal input and the three answers a reader needs to judge it:
// TypeScript at its defaults (what callers get today), TypeScript with the setting, Rust with it.
type AuditRow = {
  readonly group: string;
  readonly input: string;
  readonly tsDefault: string;
  readonly tsSet: string;
  readonly rustSet: string;
};
const escape = (text: string): string =>
  text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
const auditPage = (rows: readonly AuditRow[]): string =>
  [
    "<!doctype html><meta charset=utf-8><title>TypeScript-Rust parity</title>",
    "<style>body{font:14px system-ui;margin:2em}pre{white-space:pre-wrap;margin:0}td{vertical-align:top;border-top:1px solid #ccc;padding:.4em}</style>",
    `<p>${String(rows.length)} differing groups.</p><table><tr><th>group<th>minimal input<th>TypeScript, defaults<th>TypeScript, setting<th>Rust, setting`,
    ...rows.map(
      (row) =>
        `<tr><td>${escape(row.group)}<td><pre>${escape(row.input)}</pre><td><pre>${escape(row.tsDefault)}</pre><td><pre>${escape(row.tsSet)}</pre><td><pre>${escape(row.rustSet)}</pre>`,
    ),
    "</table>",
  ].join("\n");

type Engine = Extract<ReturnType<typeof loadBunFfi>, { ok: true }>["value"];

/** Whether TypeScript and Rust answer `text` differently on `surface` under `options`. */
const differs = async (
  engine: Engine,
  text: string,
  options: CorpusOptions,
  surface: string,
): Promise<boolean> => {
  const row = { id: "min", text };
  let expected: string | undefined;
  try {
    expected = observeCase({ ...row, options }).observed[surface];
  } catch {
    return false; // An input TypeScript refuses under these options is no smaller witness.
  }
  const actual = await observeEngine(engine, row, options, "bun-ffi");
  return !("unsupported" in actual) && expected !== undefined && actual[surface] !== expected;
};

/**
 * The smallest input (by whole code points) that still differs: delta debugging, removing ever
 * smaller parts while the difference holds. A group's cause is read off this, never off the raw
 * row, which mixes the cause with whatever else the input holds.
 */
const minimise = async (
  engine: Engine,
  text: string,
  options: CorpusOptions,
  surface: string,
): Promise<string> => {
  let units = codePoints(text);
  let parts = 2;
  while (units.length >= 2) {
    const size = Math.ceil(units.length / parts);
    let reduced = false;
    for (let start = 0; start < units.length; start += size) {
      const candidate = [...units.slice(0, start), ...units.slice(start + size)];
      // eslint-disable-next-line no-await-in-loop -- each try decides the next cut.
      if (candidate.length > 0 && (await differs(engine, candidate.join(""), options, surface))) {
        units = candidate;
        parts = Math.max(parts - 1, 2);
        reduced = true;
        break;
      }
    }
    if (!reduced) {
      if (size === 1) break;
      parts = Math.min(parts * 2, units.length);
    }
  }
  return units.join("");
};

const main = async (): Promise<number> => {
  const flag = process.argv.indexOf("--only");
  const only = new Set(
    flag < 0
      ? []
      : process.argv
          .slice(flag + 1)
          .flatMap((ids) => ids.split(","))
          .filter(Boolean),
  );
  if (flag >= 0 && only.size === 0) throw new Error("parity: --only needs at least one seed id");
  const rows = inputs(only);
  const selected = new Set(rows.map((row) => row.id));
  const missing = [...only].filter((id) => !selected.has(id));
  if (missing.length > 0) throw new Error(`parity: no input for ${missing.join(", ")}`);
  const loaded = loadBunFfi(buildLibrary());
  if (!loaded.ok) throw new Error(`bun-ffi: load failed: ${loaded.failure.reason}`);
  const engine = loaded.value;
  const differences = new Map<
    string,
    {
      count: number;
      seeds: string[];
      example: string;
      text?: string;
      row: Case;
      tsSet: string;
      rustSet: string;
      options: CorpusOptions;
      surface: string;
    }
  >();
  const lacks = new Map<string, number>();
  // Surfaces TypeScript answered and the binding cannot be asked for (`project`, `normalize`,
  // `shape`, ...): printed with their counts, so the verbs Rust is never compared on stay visible.
  const uncompared = new Map<string, number>();
  // A variant TypeScript refuses for an input (a stream-only setting on whole input) is counted and
  // printed, never skipped in silence: a silent skip is exactly how a gap hides.
  const refused = new Map<string, number>();
  // Both packages' answers under defaults, per row and surface. A setting whose answers on BOTH
  // sides equal these changed nothing, so its difference is the default difference again (an
  // echo): counted, never grouped, or every variant repeats the default groups and buries the
  // differences a setting causes. A setting that moves either side's answer is still compared.
  const baseline = new Map<string, readonly [string, string]>();
  let echoes = 0;
  let replacement = 0;
  let compared = 0;
  const audit: AuditRow[] = [];
  try {
    // Corner inputs run under defaults only; every variant runs over the bank's own rows.
    const plan: [Variant, readonly Case[]][] = [
      ...variants().map((variant): [Variant, readonly Case[]] => [variant, rows]),
      [{ label: "defaults (corners)", options: {} }, corners(rows)],
    ];
    // Progress on stderr, one line per variant and per minimised group: a long run must show which
    // phase it is in and how far along, or a stall and slow progress look the same.
    let step = 0;
    for (const [variant, cases] of plan) {
      const started = performance.now();
      step++;
      for (const row of cases) {
        let expected: Record<string, string>;
        try {
          expected = observeCase({ ...row, options: variant.options }).observed;
        } catch (error) {
          const key = `${variant.label}: ${error instanceof Error ? error.message.split("\n")[0] : String(error)}`;
          refused.set(key, (refused.get(key) ?? 0) + 1);
          continue;
        }
        // eslint-disable-next-line no-await-in-loop -- one engine parser per case, released before the next.
        const actual = await observeEngine(engine, row, variant.options, "bun-ffi");
        if ("unsupported" in actual) {
          lacks.set(actual.unsupported, (lacks.get(actual.unsupported) ?? 0) + 1);
          continue;
        }
        for (const surface of Object.keys(expected))
          if (!(surface in actual)) uncompared.set(surface, (uncompared.get(surface) ?? 0) + 1);
        for (const [surface, answer] of Object.entries(actual)) {
          const ts = expected[surface];
          if (ts === undefined) continue;
          compared++;
          const at = `${row.id} ${surface}`;
          if (variant.label === "defaults") baseline.set(at, [ts, answer]);
          if (ts === answer) continue;
          // Each package picks its own malformed-byte replacement by default (TypeScript U+FFFD,
          // Rust `?`) and no option sets it in both yet, so the difference is defaults against
          // defaults, which this command never compares; counted, never grouped. Goes once the
          // malformed-UTF-8 option exists in both and a variant sets it.
          if (ts.replaceAll("�", "?") === answer.replaceAll("�", "?")) {
            replacement++;
            continue;
          }
          const base = baseline.get(at);
          if (
            variant.label !== "defaults" &&
            base !== undefined &&
            base[0] === ts &&
            base[1] === answer
          ) {
            echoes++;
            continue;
          }
          const key = `${variant.label} ${surface}`;
          const entry = differences.get(key) ?? {
            count: 0,
            seeds: [],
            example: "",
            ...(row.text === undefined ? {} : { text: row.text }),
            row,
            tsSet: ts,
            rustSet: answer,
            options: variant.options,
            surface,
          };
          entry.count++;
          if (entry.seeds.length < 8) entry.seeds.push(row.id);
          if (entry.example === "") entry.example = `${row.id}\n${around(ts, answer)}`;
          differences.set(key, entry);
        }
      }
      console.error(
        `parity: variant ${String(step)}/${String(plan.length)} ${variant.label}: ${String(cases.length)} inputs, ${(performance.now() - started).toFixed(0)} ms`,
      );
    }
    let minimised = 0;
    for (const [group, entry] of differences) {
      minimised++;
      const started = performance.now();
      // A group without a text input (chunks, bytes) cannot be minimised by code point; it is shown
      // whole with the answers already recorded, never left off the page.
      if (entry.text === undefined) {
        let tsDefault: string;
        try {
          tsDefault =
            observeCase({ ...entry.row, options: {} }).observed[entry.surface] ?? "(no answer)";
        } catch (error) {
          tsDefault = `(refused: ${error instanceof Error ? (error.message.split("\n")[0] ?? "") : String(error)})`;
        }
        audit.push({
          group,
          input: JSON.stringify(entry.row.chunks ?? entry.row.bytes ?? null),
          tsDefault,
          tsSet: entry.tsSet,
          rustSet: entry.rustSet,
        });
        continue;
      }
      // eslint-disable-next-line no-await-in-loop -- the engine serves one case at a time.
      const input = await minimise(engine, entry.text, entry.options, entry.surface);
      const row = { id: "min", text: input };
      // The minimiser proved the input valid only under the setting; at defaults TypeScript may
      // refuse it, and that refusal is an answer the page shows, never a crash of the report.
      const at = (options: CorpusOptions): string => {
        try {
          return observeCase({ ...row, options }).observed[entry.surface] ?? "(no answer)";
        } catch (error) {
          return `(refused: ${error instanceof Error ? (error.message.split("\n")[0] ?? "") : String(error)})`;
        }
      };
      // eslint-disable-next-line no-await-in-loop -- the engine serves one case at a time.
      const rust = await observeEngine(engine, row, entry.options, "bun-ffi");
      audit.push({
        group,
        input: JSON.stringify(input),
        tsDefault: at({}),
        tsSet: at(entry.options),
        rustSet:
          "unsupported" in rust
            ? `(refused: ${rust.unsupported})`
            : (rust[entry.surface] ?? "(no answer)"),
      });
      entry.example = `minimal ${JSON.stringify(input)} (from ${entry.example})`;
      console.error(
        `parity: minimised ${String(minimised)}/${String(differences.size)} ${group}: ${String(codePoints(entry.text).length)} -> ${String(codePoints(input).length)} code points, ${(performance.now() - started).toFixed(0)} ms`,
      );
    }
  } finally {
    engine.close();
  }
  console.log(
    `parity: host keys without a direct parser field: ${OPTIONS_WITHOUT_WIRE_FIELD.join(", ")}. Check resolved switches and direct Rust calls before assigning a gap.`,
  );
  // A fixed binding choice may still be configurable in the crate.
  const tsKinds = Object.keys(RECOVER_BITS).filter((kind) => !(kind in DEFAULT_OPTIONS.recover));
  console.log(
    `parity: settings fixed by the binding: ${FIXED_BY_BINDING.join(", ") || "none"}. Rust switches absent from host recover: ${tsKinds.join(", ") || "none"}.`,
  );
  console.log(
    `parity: TypeScript answers with no binding observation: ${[...uncompared].map(([surface, count]) => `${surface} ${String(count)}`).join(", ") || "none"}`,
  );
  for (const [key, count] of refused)
    console.log(`parity: TypeScript refused ${String(count)} cases: ${key}`);
  for (const [option, count] of lacks)
    console.log(`parity: binding refused ${String(count)} cases setting ${option}`);
  const sorted = [...differences].toSorted(([, x], [, y]) => y.count - x.count);
  for (const [key, entry] of sorted)
    console.log(
      `  ${key}: ${String(entry.count)} rows (${entry.seeds.join(" ")})\n    ${entry.example}`,
    );
  console.log(
    `parity: ${String(compared)} answers compared, ${String(sorted.length)} differing variant-surface groups, ${String(echoes)} answers equal to the defaults difference, ${String(replacement)} equal after folding U+FFFD to ? (neither grouped)`,
  );
  // One file, overwritten by every run, so it never grows.
  const page = join(tmpdir(), "pjr-parity.html");
  writeFileSync(page, auditPage(audit));
  console.log(`parity: audit page ${page}`);
  // Recorded profiles can reach additional surfaces but use the same binding configuration.
  console.log(
    "parity: recorded crate profiles (scripts/rust/conform.ts). Check direct Rust defaults separately.",
  );
  const crate = spawnSync(
    "bun",
    ["scripts/rust/conform.ts", ...(only.size === 0 ? [] : ["--only", ...only])],
    { stdio: "inherit" },
  );
  return sorted.length === 0 && crate.status === 0 ? 0 : 1;
};

if (import.meta.main) process.exit(await main());
