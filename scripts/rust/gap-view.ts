// SPDX-License-Identifier: Apache-2.0
import { parseArgs } from "node:util";
import { inspection } from "./inspection";
import { repeatedDeclaration } from "../../rust/bench/jobs";
import { replayCoverage, replayJob, usesFixture, type Job } from "./benchmark-jobs";
import { comparisonSettings } from "./comparison-settings";
import {
  expand,
  records,
  routes,
  sides,
  verdicts,
  type Counts,
  type Delivery,
  type Entry,
  type Summary,
} from "./gap-records";

const {
  positionals: [path, option, extra],
  values: { all, id, html },
} = parseArgs({
  args: Bun.argv.slice(2),
  allowPositionals: true,
  options: { all: { type: "boolean" }, id: { type: "string" }, html: { type: "string" } },
});
if (
  path === undefined ||
  path === "" ||
  extra !== undefined ||
  (html !== undefined &&
    (html === "" || all === true || option !== undefined || id !== undefined)) ||
  (all === true && (option !== undefined || id !== undefined))
)
  throw new Error(
    "Use bun scripts/rust/gap-view.ts <report.jsonl[.gz]> [setting] [--id input] or --all or --html <measured-revision>",
  );

// Control rows can link distant inputs. Index just the IDs and counts.
// Only a detail request needs to revisit the potentially large payloads.

function counts(): Counts {
  const empty = () => ({ matched: 0, differs: 0, pending: 0, missing: 0, blocked: 0 });
  return { typescript: empty(), rust: empty(), nativeRecovery: empty() };
}
const inputs = new Map<string, Counts>();
const settings = new Map<string, Set<string>>();
const effects = new Map<string, Counts>();
const directCalls = new Map<string, Pick<Counts, "typescript" | "rust">>();
const gaps = new Set<string>();
const absent = new Set<string>();
const scanner = new Set<string>();
// Both native switches share one text/byte cross-product. The binding
// fixes them, so its replay cannot stand in for these native calls.
const writerSettings = new Set<string>();
const writerChecks = counts();
const writerRows: string[] = [];
// A diagnostic identifies a particular operation, never all calls on its input.
const witnessed = new Map<string, string[]>();
const repairs = new Map<string, Counts>();
const required = new Map<string, Counts>();
const witnessIds = new Set<string>();
const kinds: Record<string, number> = Object.create(null) as Record<string, number>;
const matrix = option === undefined && id === undefined && all !== true;
const problems: string[] = [];
const report = html === undefined ? undefined : inspection(path, html);
const benchmarkAnswers: Job[] = [];
let problemForInput = false;
// A mismatch can carry an entire benchmark result. Keep only its location
// until the summary validates the report. Detail mode streams the original.
function recordProblem(row: Entry) {
  if (id !== undefined && (row.id === id || row.control === id)) problemForInput = true;
  if (!matrix) return;
  const { kind, setting, name, id: input, control, surface, side, file, build, job } = row;
  problems.push(
    JSON.stringify({ kind, setting, name, id: input, control, surface, side, file, build, job }),
  );
}
const profiles = new Map<number, string>();
let summary: Summary | undefined;
let fixture: Entry | undefined;

for await (const { row, line } of records(path)) {
  if (summary) throw new Error("Unexpected data after report summary");
  if (row.kind === "summary") {
    summary = row as Entry & Summary;
    continue;
  }
  kinds[row.kind] = (kinds[row.kind] ?? 0) + 1;
  if (report) report.collect(row);
  else if (matrix) {
    if (row.kind === "benchmark input") fixture = row;
    const benchmark = replayJob(row);
    if (benchmark) {
      usesFixture(benchmark, fixture);
      benchmarkAnswers.push(benchmark);
    }
  }
  if (row.kind === "profile" && row.p !== undefined) profiles.set(row.p, line);
  if (row.kind === "input" && row.id !== undefined) {
    if (inputs.has(row.id)) throw new Error("Repeated input " + row.id);
    inputs.set(row.id, counts());
  }
  if (row.kind === "TypeScript scanner control" && row.id !== undefined) scanner.add(row.id);
  if (row.kind === "writer input") {
    for (const name of row.fixed ?? []) writerSettings.add(name);
    writerRows.push(line);
  } else if (
    row.form !== undefined &&
    (row.kind === "writer matched" ||
      row.kind === "writer differs" ||
      row.kind === "missing writer")
  ) {
    if (!row.side) throw new Error("Missing writer side for " + row.form);
    const outcome =
      row.kind === "writer matched"
        ? "matched"
        : row.kind === "writer differs"
          ? "differs"
          : "missing";
    writerChecks[sides[row.side]][outcome]++;
    writerRows.push(line);
  }
  if (row.kind === "capability gap" && row.name !== undefined) absent.add(row.name);
  if (row.kind === "direct controls" && row.name !== undefined && row.calls) {
    settings.set(row.name, new Set());
    directCalls.set(row.name, row.calls);
  }
  if (row.kind === "repair") repairs.set("repair:" + row.name, counts());
  if (row.kind === "witnesses" && row.entry?.startsWith("repair:") === true) {
    for (const key of row.keys ?? []) {
      const entries = witnessed.get(key) ?? [];
      entries.push(row.entry);
      witnessed.set(key, entries);
      if (row.entry === option) witnessIds.add(key.slice(0, key.lastIndexOf(" ")));
    }
  }
  if (row.setting !== undefined && row.id !== undefined && row.control !== undefined) {
    const ids = settings.get(row.setting) ?? new Set<string>();
    ids.add(row.control).add(row.id);
    settings.set(row.setting, ids);
    if (row.kind !== "control") {
      const { side } = row;
      const tally = effects.get(row.setting) ?? counts();
      const outcome =
        row.kind === "effect matched"
          ? "matched"
          : row.kind === "effect differs"
            ? "differs"
            : "missing";
      if (side === undefined) for (const route of routes) tally[route][outcome]++;
      else tally[sides[side]][outcome]++;
      effects.set(row.setting, tally);
      if (outcome !== "matched") recordProblem(row);
    }
  }
  if (
    row.name !== undefined &&
    (row.kind === "paired profiles" || row.kind === "missing isolated profiles")
  ) {
    if (!settings.has(row.name)) settings.set(row.name, new Set());
    if (row.kind === "missing isolated profiles" || (row.partial ?? 0) > 0) gaps.add(row.name);
  }
  if (
    row.kind === "capability gap" ||
    row.kind === "missing comparison" ||
    row.kind === "stream mismatch" ||
    (row.kind.endsWith(" differs") && !row.kind.startsWith("effect "))
  )
    recordProblem(row);
  if (
    row.kind === "missing TypeScript answer" ||
    ("judgment" in row && typeof row.judgment === "object")
  ) {
    const delivery = row as Delivery;
    const witnesses = witnessed.get(delivery.id + " " + delivery.surface);
    const targets = row.requiredRepairs?.map((entry) => {
      if (!repairs.has(entry)) throw new Error("Undeclared repair " + entry);
      if (entry === option) witnessIds.add(delivery.id);
      const calls = required.get(entry) ?? counts();
      required.set(entry, calls);
      return calls;
    });
    const tally = inputs.get(delivery.id);
    if (!tally) throw new Error("Delivery without input " + delivery.id);
    for (const route of routes) {
      const result =
        row.kind === "missing TypeScript answer" ? "missing" : delivery.judgment[route];
      if (!verdicts.includes(result))
        throw new Error("Missing verdict for " + route + " " + delivery.id);
      tally[route][result]++;
      if (targets) for (const calls of targets) calls[route][result]++;
      if (witnesses)
        for (const entry of witnesses) {
          const repair = repairs.get(entry);
          if (!repair) throw new Error("Undeclared repair " + entry);
          repair[route][result]++;
        }
    }
  }
}
if (!summary || inputs.size === 0 || inputs.size !== summary.totals.input)
  throw new Error("Incomplete report. Wait for the final summary or regenerate with --gaps.");
for (const kind of new Set([...Object.keys(kinds), ...Object.keys(summary.totals)]))
  if (kinds[kind] !== summary.totals[kind])
    throw new Error("Record count disagrees with summary for " + kind);

function sum(ids: Iterable<string>) {
  const total = counts();
  for (const key of ids) {
    const tally = inputs.get(key);
    if (!tally) continue; // Missing control inputs have their own effect record.
    for (const route of routes) for (const v of verdicts) total[route][v] += tally[route][v];
  }
  return total;
}
const total = sum(inputs.keys());
for (const route of routes)
  for (const v of verdicts)
    if (total[route][v] !== (summary.corpus[route][v] ?? (v === "blocked" ? 0 : undefined)))
      throw new Error("Delivery count disagrees with summary for " + route + " " + v);

// Absence in an archive must not erase a current obligation. Raw input
// dumps need no constructor comparison.
const fields = all === true || id !== undefined ? undefined : await comparisonSettings();
for (const name of fields?.required ?? []) {
  if (writerSettings.has(name) || directCalls.has(name)) continue;
  if (!settings.has(name)) settings.set(name, new Set());
  if (!effects.has(name)) gaps.add(name);
}
// Old exports could close with a missing capability or partial controls.
// Retain their counts, but judge completeness against today's requirements.
if (absent.size > 0) summary.pending["capability gap"] = absent.size;
if (gaps.size > 0) summary.pending["missing isolated profiles"] = gaps.size;
if (kinds[repeatedDeclaration] !== undefined)
  summary.pending[repeatedDeclaration] = kinds[repeatedDeclaration];
summary.complete &&= Object.keys(summary.pending).length === 0;
const repairFilter = option !== undefined && repairs.has(option);
const writerFilter = option !== undefined && writerSettings.has(option);
if (option !== undefined && !settings.has(option) && !repairFilter && !writerFilter)
  throw new Error("Unknown setting " + option + ". Omit it to list settings.");
if (id !== undefined && !inputs.has(id) && !problemForInput) throw new Error("Unknown input " + id);
if (report && fields) {
  await report.write(summary, {
    fields,
    settings: new Map([...settings].map(([key, ids]) => [key, sum(ids)])),
    effects,
    directCalls,
    absent,
    gaps,
    repairs,
    required,
    writerSettings,
    writerChecks,
  });
} else if (matrix) {
  // Keep the footer historical. Only the current verdict depends on live declarations.
  const { missing, replayPending } = await replayCoverage(benchmarkAnswers);
  for (const gap of missing) problems.push(JSON.stringify(gap));
  summary.complete &&= Object.keys(replayPending).length === 0;
  const unpaired = new Set(inputs.keys());
  console.log("Setting\tTypeScript\tRust binding\tRust native recovery\tDirect TS / Rust");
  console.log(
    "Effects matched/differ/missing | deliveries or direct calls matched/differ/unchecked/missing/blocked",
  );
  for (const [name, ids] of [...settings].toSorted(([a], [b]) => a.localeCompare(b))) {
    for (const key of ids) unpaired.delete(key);
    const calls = sum(ids);
    const checks = effects.get(name);
    const direct = directCalls.get(name);
    // A native driver call supplies no binding verdict. A missing counterpart
    // differs from both an untested call and a successful boundary stop.
    if (direct) {
      const ts = verdicts.map((v) => direct.typescript[v] ?? 0).join("/");
      const observed = verdicts.map((v) => direct.rust[v] ?? 0).join("/");
      const rust = absent.has(name) ? "unavailable" : observed;
      const scope =
        name === "signal"
          ? " (iterator drop and separate boundary stop" +
            (absent.has(name) ? " " + observed : "") +
            ")"
          : "";
      console.log([name, "—", "—", "—", "TypeScript " + ts + "  Rust " + rust + scope].join("\t"));
      continue;
    }
    console.log(
      [
        name,
        ...routes.map((route) => {
          const e = checks?.[route];
          const label =
            e && e.matched + e.differs + e.missing > 0
              ? [e.matched, e.differs, e.missing].join("/")
              : "unchecked";
          return label + " | " + verdicts.map((v) => calls[route][v]).join("/");
        }),
        gaps.has(name) ? "missing isolated profiles" : "",
      ].join("\t"),
    );
  }
  for (const name of writerSettings) {
    const checks = (side: "rust" | "typescript") =>
      verdicts.map((v) => writerChecks[side][v]).join("/");
    console.log(
      [
        name,
        "unavailable",
        "fixed",
        "—",
        "TypeScript default " + checks("typescript") + "  Rust native " + checks("rust"),
      ].join("\t"),
    );
  }
  console.log("Unpaired inputs", unpaired.size, JSON.stringify(sum(unpaired)));
  console.log("Repair deliveries\tTypeScript\tRust binding\tRust native recovery");
  for (const [name, calls] of [...repairs].toSorted(([a], [b]) => a.localeCompare(b)))
    for (const [label, results] of [
      ["required", required.get(name)],
      ["observed", calls],
    ] as const)
      console.log(
        [
          name + " " + label,
          ...routes.map((route) =>
            results ? verdicts.map((v) => results[route][v]).join("/") : "unchecked",
          ),
        ].join("\t"),
      );
  console.log("All deliveries", JSON.stringify(total));
  console.log(
    "Separate controls",
    scanner.size,
    "TypeScript scanner calls,",
    kinds["stream observation"] ?? 0,
    "stream observations",
  );
  for (const location of problems) console.log(location);
  console.log("Export judgments complete", summary.complete);
  console.log(
    "Setting effects differing",
    kinds["effect differs"] ?? 0,
    "Capability gaps",
    kinds["capability gap"] ?? 0,
  );
  console.log("Open evidence", JSON.stringify(summary.pending));
  console.log("Current benchmark gaps", JSON.stringify(replayPending));
} else if (writerFilter) {
  if (id !== undefined) throw new Error("Writer controls use their own text and bytes. Omit --id.");
  console.log(writerRows.join("\n"));
} else {
  const selected = repairFilter
    ? witnessIds
    : option === "builtinParsers"
      ? scanner
      : option === undefined
        ? undefined
        : settings.get(option);
  if (selected && id !== undefined && !selected.has(id))
    throw new Error("No comparison for " + option + " on " + id);
  // Keep the original input line intact. Re-encoding JSON through a double
  // would erase the very digits that distinguish an exact result.
  const output = Bun.stdout.writer();
  let bytes = 0;
  let names: string[] = [];
  for await (const { row, line } of records(path)) {
    if (id !== undefined && row.id !== id && row.control !== id) continue;
    if (option !== undefined) {
      if (
        repairFilter &&
        ((row.kind.startsWith("missing ") && row.entry === option) ||
          (row.kind === "repair" && "repair:" + row.name === option))
      ) {
        await output.write(line + "\n");
        continue;
      }
      if (
        repairFilter &&
        row.surface !== undefined &&
        row.requiredRepairs?.includes(option) !== true &&
        witnessed.get(row.id + " " + row.surface)?.includes(option) !== true
      )
        continue;
      // Publication and cancellation both compare against unrestricted previews.
      if (
        row.setting !== undefined &&
        row.setting !== option &&
        !(
          row.setting === "preview" &&
          (option === "signal" || option === "pacing") &&
          "request" in row &&
          row.request === 0
        )
      )
        continue;
      if (row.id !== undefined && selected?.has(row.id) !== true && row.setting !== option)
        continue;
      if (
        row.id === undefined &&
        row.name !== option &&
        !(["signal", "pacing", "preview"].includes(option) && row.kind.startsWith("stream "))
      )
        continue;
    }
    let result = line;
    if (row.kind === "input" && row.id !== undefined) {
      if (all !== true && row.p !== undefined) {
        const profile = profiles.get(row.p);
        if (profile !== undefined) {
          await output.write(profile + "\n");
          profiles.delete(row.p);
        }
      }
      names = [];
      for (const [name, ids] of settings) if (ids.has(row.id)) names.push(name);
    }
    if ("judgment" in row && typeof row.judgment === "object") {
      const delivery = row as Delivery;
      const { judgment, expected, actual, ...job } = expand(delivery);
      result = JSON.stringify({
        ...job,
        judgment,
        settings: names,
        witnesses: witnessed.get(delivery.id + " " + delivery.surface),
        expected,
        actual,
      });
    }
    const written = output.write(result + "\n");
    bytes += typeof written === "number" ? written : await written;
    if (bytes >= 262144) {
      await output.flush();
      bytes = 0;
    }
  }
  await output.flush();
}
