// SPDX-License-Identifier: Apache-2.0
import { closeSync, mkdirSync, openSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { asyncBench, benchmarkJobs } from "./benchmark-jobs";
import { decodedChunks } from "./source-stream";
import { byteText, encodedInput, wide32 } from "./source-bytes";
import { leanReader } from "./lean-answers";
import { benchmarkAnswers } from "./benchmark-answer";
import { benchFiles } from "../../rust/bench/bench-files";
import {
  executable,
  jobKey,
  judgment as benchmarkJudgment,
  rustBench,
  unanswered,
  unjudged,
  wholeBench,
} from "../../rust/bench/jobs";
import { isDeepStrictEqual } from "node:util";
import { asyncWorkload, asyncWorkloadIds, asyncWorkloadSize } from "../../bench/async-cases";
import { asyncSource } from "../../bench/async-source";
import { workloadIdentity } from "../../bench/async-oracle";
import { asyncSchedule } from "../../bench/async-routes";
import { wholeRoutes } from "../../bench/whole-routes";
import { parse } from "../../src/index";
import type { AzaJsonParserOptions } from "../../src/options";
import { canonical } from "../corpus/canonical";
import { resultCoverage } from "../corpus/observe";
import {
  FIXED_BY_BINDING,
  RECOVER_BITS,
  WIRE_FIELDS,
} from "../../rust/js-adapters/src/engine-options.generated";
import { DEFAULT_OPTIONS, RECOVERY_FLAG, resolveOptions } from "../../src/options";
import { comparisonSettings } from "./comparison-settings";
import { builtinAllowed } from "../../src/builtin-route";
import { featuresOf } from "../corpus/profile";
import { REPAIR_PENALTY } from "../../src/types";
import { WHOLE_VERBS, directStreamControls, missingRustControls } from "../corpus/observe";
import { encodeWildcards } from "../corpus/selectors";
import { streamControls } from "./stream-controls";
import { writerControls, writerExpectation, writerTarget } from "./writer-controls";
import { settingEffects } from "./setting-effects";
import { projectionDelivery } from "./source-schema";
import { scalarOverflow, sourceAbsence, sourceReader } from "./source-delivery";
import { judgeRecovery } from "./recovery-value";
import type { ContractHeader } from "../corpus/selectors";
import type { Row } from "../corpus/record";
import type { Replay } from "./replay";

// A group control must change exactly its own bits. A partial override is a
// different caller request and cannot stand in for the group.
function contrast(profiles: ContractHeader["profiles"]) {
  const groups = new Map<string, string[]>();
  for (const [kind, flag] of Object.entries(RECOVERY_FLAG)) {
    if (typeof flag === "string")
      groups.set(flag, [...(groups.get(flag) ?? []), "recover." + kind]);
  }
  const flat = profiles.map(
    ({ recover, ...rest }) =>
      new Map([
        ...Object.entries(rest),
        ...Object.entries(recover ?? {}).map(([k, v]) => ["recover." + k, v] as const),
      ]),
  );
  const cache = new Map<number, string | undefined>();
  return (a: number, b: number) => {
    const key = Math.min(a, b) * flat.length + Math.max(a, b);
    if (!cache.has(key)) {
      const left = flat[a],
        right = flat[b];
      if (!left || !right) throw new Error("Missing replay profile");
      const diff = [...new Set([...left.keys(), ...right.keys()])].filter(
        (name) => !isDeepStrictEqual(left.get(name), right.get(name)),
      );
      const flag = diff.find((name) => groups.has(name));
      const bits = flag === undefined ? undefined : groups.get(flag);
      if (flag !== undefined && bits)
        cache.set(
          key,
          diff.length === bits.length + 1 &&
            bits.every(
              (bit) => left.get(bit) === left.get(flag) && right.get(bit) === right.get(flag),
            )
            ? flag
            : undefined,
        );
      else cache.set(key, diff.length === 1 ? diff[0] : undefined);
    }
    return cache.get(key);
  };
}

// Check budgets before treating the full decoded source as the promised value.
export function sourceValue(
  row: Row,
  profile: ContractHeader["profiles"][number],
  read: ReturnType<typeof sourceReader>,
) {
  const chunks = row.chunks && decodedChunks(row.chunks);
  let text = chunks ? chunks.join("") : row.text;
  // Only EOF flushes an incomplete last code point into the final value.
  const encoded =
    row.chunks?.every((part) => typeof part !== "string") === true ? encodedInput(row) : row.bytes;
  if (encoded !== undefined) text = byteText(encoded);
  if (text === undefined) return undefined;
  // Only the undecided bare root is charged to the scalar budget.
  // Neither total input length nor the borrowed active chunk is carry.
  const limit = Math.min(
    profile.maxScalar ?? Infinity,
    chunks ? (profile.maxBuffer ?? Infinity) : Infinity,
  );
  if (limit > 0 && text.length > limit && !/^\s*[[{"']/u.test(text)) {
    const overflow = scalarOverflow(row, profile, text, limit);
    if (overflow) return overflow;
  }
  const absent = profile.view && chunks ? undefined : sourceAbsence(row, profile, text);
  if (absent) return absent;
  return read(row, profile, text, chunks);
}

const whole = WHOLE_VERBS.map(([surface]) => surface);
const withShape = [...whole, "shape"];
const stream = ["fed", "ended"];
// Observations alone cannot reveal an output omitted by both runners.
function requiredOutputs(
  row: Row,
  profile: ContractHeader["profiles"][number],
  writer: ReturnType<typeof writerTarget>,
) {
  if (row.chunks) {
    if (profile.fragments !== undefined && profile.fragments !== false)
      return [...stream, "boundaries"];
    if (profile.view !== undefined) return [...stream, "views"];
    return row.schema ? [...stream, "partials"] : stream;
  }
  const base = profile.select ? whole : withShape;
  const outputs = [...base];
  if (!profile.select && profile.diagnostics !== false && profile.diagnostics !== undefined)
    outputs.push("parseBare");
  // Writers consume a successful root. A missing writer must not erase its own job.
  if (writer) {
    outputs.push("stringify");
    if (row.stringifyBounds === true) {
      outputs.push("stringifyAt", "stringifyAbove");
      if (writer.value.length > 1) outputs.push("stringifyBelow");
    }
  }
  if (row.schema) outputs.push("schema", "project");
  if (row.normalize) outputs.push("normalize");
  return outputs;
}

type TracedReplay = Pick<Replay, "answer"> & { routes: ReadonlyMap<string, string> };

export async function writeGaps(
  path: string,
  header: ContractHeader,
  rows: Iterable<Row>,
  replays: { binding: TracedReplay; native: TracedReplay },
  skipped: ReadonlyMap<number, string>,
  streamBinary: string,
  writerBinary: string,
  decode: (text: string) => unknown,
  replayRevision: () => string | undefined,
) {
  const { required: settings } = await comparisonSettings();
  const { declared, take, standalone } = await benchmarkJobs();
  if (!header.jobs) throw new Error("Missing required calls. Record with --comparisons.");
  const required = new Map(Object.entries(header.jobs));
  const counts = () => ({ matched: 0, differs: 0, pending: 0, missing: 0, blocked: 0 });
  const corpus = { typescript: counts(), rust: counts(), nativeRecovery: counts() };
  // Reports go to `evidence/` (rust/docs/conformance.md), which a fresh checkout does not have yet.
  mkdirSync(dirname(path), { recursive: true });
  const fd = openSync(path, "wx", 0o600);
  const totals: Record<string, number> = {};
  const pending: Record<string, number> = {};
  const need = (reason: string) => {
    pending[reason] = (pending[reason] ?? 0) + 1;
  };
  let buffer = "";
  const emit = (kind: string, entry: object) => {
    totals[kind] = (totals[kind] ?? 0) + 1;
    buffer += JSON.stringify({ kind, ...entry }, encodeWildcards) + "\n";
    if (buffer.length >= 262144) {
      writeFileSync(fd, buffer);
      buffer = "";
    }
  };
  try {
    // Direct native calls never exercise either wire replay. Keep their
    // outcomes separate so a successful stop cannot clear a binding gap.
    const directCalls = new Map<
      string,
      { typescript: ReturnType<typeof counts>; rust: ReturnType<typeof counts> }
    >();
    const tally = (
      name: string,
      side: "typescript" | "rust",
      result: keyof ReturnType<typeof counts>,
    ) => {
      const checks = directCalls.get(name) ?? { typescript: counts(), rust: counts() };
      checks[side][result]++;
      directCalls.set(name, checks);
    };
    await streamControls(streamBinary, emit, tally);
    for (const [p, profile] of header.profiles.entries())
      emit("profile", { p, settings: profile, unsupported: skipped.get(p) });
    // Keep declarations independent of answers so a missing call cannot
    // shrink the workload. Only matched deliveries may share expected bytes.
    const [dir, lean] = await Promise.all([benchFiles(), leanReader()]);
    const builds = new Map<string, string[]>();
    for (const job of declared.values()) {
      if (job.file === rustBench && job.build !== "lean" && typeof job.job === "string") {
        const build = executable(job.build);
        const batch = builds.get(build) ?? [];
        batch.push(job.job);
        builds.set(build, batch);
      }
    }
    // A single real-file answer can be larger than all generated records.
    // Consume it at the join and keep only outstanding declarations.
    const run = (file: string, build = "default", group: string[] = []) =>
      benchmarkAnswers(
        file,
        group,
        build,
        file === rustBench ? dir : undefined,
        (answer, matched) => {
          const job = take(file, answer.job, build);
          if (
            file === rustBench &&
            build === "default" &&
            typeof answer.job === "string" &&
            answer.input !== undefined &&
            answer.expected !== null
          ) {
            const requested = declared.has(jobKey(file, answer.job, "lean"));
            const result = requested ? lean(answer.job, answer.input, answer.expected) : undefined;
            if (result) {
              emit(benchmarkJudgment(file, result.matched), {
                ...take(file, answer.job, "lean"),
                input: answer.input,
                actual: result.actual,
                expected: answer.expected,
              });
            }
          }
          // A matching file value is recoverable from the pinned input.
          // Keep the original text for writers and every failed comparison.
          const shared =
            matched &&
            answer.fixture !== undefined &&
            answer.expected === null &&
            !String(answer.job).includes("-write-");
          emit(benchmarkJudgment(file, matched), {
            ...job,
            ...answer,
            actual: shared || answer.actual === answer.expected ? undefined : answer.actual,
          });
        },
      );
    // Cargo unifies features within each build. Isolate writer policies
    // and share the pinned directory across all variants.
    await Promise.all([
      ...Array.from(builds, ([build, group]) => run(rustBench, build, group)),
      ...standalone.map((file) => run(file)),
    ]);
    for (const { count, name, fixture, routes } of wholeRoutes()) {
      const { text, value } = fixture;
      const cut = "cut" in fixture ? fixture.cut : undefined;
      const file = wholeBench;
      emit("benchmark input", { file, count, name, text, expected: value, cut });
      for (const { id: route, settings: options, check } of routes) {
        const { answer, matched: matchesSource } = check();
        const result = matchesSource ? { ...answer, value: undefined } : answer;
        emit(benchmarkJudgment(file, matchesSource), {
          ...take(file, [count, name, route]),
          options,
          runtime: "bun",
          result,
        });
      }
    }
    for (const { workload: id, routes } of asyncSchedule(asyncWorkloadIds)) {
      const workload = asyncWorkload(id, asyncWorkloadSize);
      const file = asyncBench;
      const expected = canonical(asyncSource(workload));
      const input = workload.input;
      emit("benchmark input", {
        file,
        ...workloadIdentity(workload),
        source: typeof input === "string" ? input : Buffer.from(input).toString("hex"),
        expected,
      });
      for (const route of routes) {
        take(file, [workload.id, route.id]);
        const job = { file, route: route.id, workload: workload.id };
        // Retain one delivery at a time. Overlapping matches can each contain the full digit string.
        // oxlint-disable-next-line no-await-in-loop
        const actual = canonical(await route.run(workload));
        const matched = actual === expected;
        emit(benchmarkJudgment(file, matched), matched ? job : { ...job, actual });
      }
    }
    for (const job of declared.values()) emit(unanswered(job.file), job);
    const isolated = contrast(header.profiles);
    const controls = new Map<
      string,
      { typescript: number; rust: number; nativeRecovery: number; pairs: number; partial: number }
    >();
    // A pair can distinguish an ignored policy only if the independent
    // expectation changes. Keep the two input IDs so either verdict is auditable.
    const decisions = new Map<string, [string, unknown]>();
    const decisionPairs = new Map<string, { control: string; id: string }>();
    // Resolve controls from the declared jobs. A missing result must never
    // promote another call with the same profile to replace its control.
    const groups = new Map<number, Map<number, string>>();
    const pairs = new Map<string, [string, string][]>();
    for (const [id, [p, source, baseline]] of required) {
      const group = groups.get(source) ?? new Map<number, string>();
      const links: [string, string][] = [];
      for (const [other, previous] of group) {
        const setting = isolated(p, other);
        if (setting === undefined) continue;
        const control =
          baseline !== undefined && required.get(baseline)?.[0] === other ? baseline : previous;
        links.push([setting, control]);
      }
      pairs.set(id, links);
      group.set(p, id);
      groups.set(source, group);
    }
    const answers = new Map<string, Row>();
    for (const entry of header.coverage.missing ?? []) {
      emit("missing witness", { entry });
      need("missing witness " + entry);
    }
    const missing = new Map<string, string[]>();
    const actual = replays.binding.answer;
    const judgments = settingEffects(
      header.profiles,
      isolated,
      actual,
      replays.native.answer,
      decode,
      emit,
    );
    for (const name of Object.keys(WIRE_FIELDS)) emit("binding field", { name });
    const blocked = new Map<string, string[]>();
    const requiredRepairs = new Set<string>();
    for (const name of new Set([
      ...Object.keys(REPAIR_PENALTY),
      ...Object.keys(DEFAULT_OPTIONS.recover),
      ...Object.keys(RECOVER_BITS),
    ])) {
      const typescriptSwitch = Object.hasOwn(DEFAULT_OPTIONS.recover, name);
      if (Object.hasOwn(REPAIR_PENALTY, name)) requiredRepairs.add("repair:" + name);
      const rustSwitch = Object.hasOwn(RECOVER_BITS, name);
      if (typescriptSwitch !== rustSwitch)
        emit("capability gap", { name: "recover." + name, typescriptSwitch, rustSwitch });
      emit("repair", {
        name,
        typescript: Object.hasOwn(REPAIR_PENALTY, name),
        typescriptSwitch,
        rustSwitch,
      });
    }
    for (const [entry, keys] of Object.entries(header.coverage.exercised))
      emit("witnesses", { entry, keys });
    const read = sourceReader();
    // Eligibility depends on the profile alone. An absent source target
    // must not erase the forced call or make matching loss count as correct.
    const scanners = new Map<number, AzaJsonParserOptions | null>();
    for (const row of rows) {
      judgments.collect(row);
      const { id, p, requested, observed, ...input } = row;
      const planned = required.get(id);
      if (planned === undefined) throw new Error("Duplicate or undeclared comparison " + id);
      if (planned[0] !== p) throw new Error("Wrong settings for " + id);
      required.delete(id);
      const profile = header.profiles[p];
      if (!profile) throw new Error("Unknown profile for " + id);
      const expected = sourceValue(row, profile, read);
      // Only substitute when every replacement came from one malformed
      // byte. A literal or escaped U+FFFD must survive on both routes.
      const bytes = encodedInput(row);
      const damaged = bytes !== undefined && !wide32(bytes) ? byteText(bytes) : undefined;
      const nativeReplacement =
        damaged?.includes("�") === true &&
        damaged.length * 2 === bytes?.length &&
        !/\\ufffd/iu.test(damaged);
      // Only whole text supplies the parse and repair arms. A stream
      // arriving first must not consume the setting's decision pair.
      if (
        row.text !== undefined &&
        expected &&
        "refusal" in expected &&
        expected.refusal !== undefined
      )
        decisions.set(id, [
          expected.refusal ?? "ok",
          "value" in expected ? expected.value : undefined,
        ]);
      const projection: Record<string, unknown> | undefined = projectionDelivery(row, profile);
      emit("input", { id, p, requested, input, expected, projection });
      // Check the scanner against the source. Neither matching values nor
      // eligibility proves which parser ran on the automatic arm.
      if (row.text !== undefined && !scanners.has(p)) {
        const options = featuresOf(profile);
        scanners.set(
          p,
          builtinAllowed(resolveOptions(options))
            ? ({ ...options, builtinParsers: false } as AzaJsonParserOptions)
            : null,
        );
      }
      const options = scanners.get(p);
      const compareScanner = (
        automatic: keyof ReturnType<typeof counts>,
        compare?: (answer: string) => "matched" | "differs" | "pending",
      ) => {
        if (!options || row.text === undefined) return;
        const scanner = canonical(parse(row.text, options));
        const agrees = scanner === observed.parse;
        const judgment = agrees ? automatic : (compare?.(scanner) ?? "missing");
        tally("builtinParsers", "typescript", judgment);
        if (judgment === "pending")
          need(expected ? "scanner remaining fields" : "scanner source expectation");
        emit("TypeScript scanner control", {
          id,
          setting: "builtinParsers",
          scanner,
          agrees,
          automatic,
          judgment,
        });
      };
      const targets = new Map<string, ReturnType<typeof writerTarget>>();
      const targetFor = (answer: string | undefined) => {
        if (answer === undefined || answer === "" || profile.select) return undefined;
        if (!targets.has(answer)) targets.set(answer, writerTarget(decode(answer)));
        return targets.get(answer);
      };
      const writer = targetFor(observed.parse);
      // Read only outcome metadata from the independent source target.
      // A caller value may itself contain a field named diagnostics.
      const targetOf = (surface: string) =>
        projection?.[surface] ??
        (expected && "deliveries" in expected ? expected.deliveries[surface] : undefined);
      const repairsOf = (surface: string, target: unknown) => {
        const entries = Object.keys(resultCoverage(surface, target)).filter((key) =>
          key.startsWith("repair:"),
        );
        for (const entry of entries) requiredRepairs.delete(entry);
        return entries.length > 0 ? entries : undefined;
      };
      for (const surface of requiredOutputs(row, profile, writer)) {
        if (Object.hasOwn(observed, surface)) continue;
        if (surface === "parse") compareScanner("missing");
        emit("missing TypeScript answer", {
          id,
          surface,
          requiredRepairs: repairsOf(surface, targetOf(surface)),
        });
        corpus.typescript.missing++;
        // The replay pairs by recorded surface. Without that key neither
        // Rust runner can supply an independently attributable comparison.
        corpus.rust.missing++;
        corpus.nativeRecovery.missing++;
        missing.set(id, [...(missing.get(id) ?? []), surface]);
      }
      answers.set(id, row);
      for (const [setting, key] of pairs.get(id) ?? []) {
        const control = answers.get(key);
        if (!control) {
          emit("missing effect pair", { setting, control: key, id });
          continue;
        }
        const surfaces = new Set([...Object.keys(observed), ...Object.keys(control.observed)]);
        const typescriptChanges: string[] = [];
        const unavailable =
          missing.size === 0
            ? []
            : [...new Set([...(missing.get(id) ?? []), ...(missing.get(control.id) ?? [])])];
        const rustChanges: string[] = [];
        const nativeChanges: string[] = [];
        for (const surface of surfaces) {
          if (unavailable.includes(surface)) continue;
          if (observed[surface] !== control.observed[surface]) typescriptChanges.push(surface);
          const a = actual(row, surface),
            b = actual(control, surface);
          const direct = replays.native.answer(row, surface);
          const prior = replays.native.answer(control, surface);
          // A view first appears on the requesting arm. A missing result on
          // that arm is a gap, while its absence on the control is expected.
          if (
            ((missingAnswer(a) || missingAnswer(direct)) && Object.hasOwn(observed, surface)) ||
            ((missingAnswer(b) || missingAnswer(prior)) && Object.hasOwn(control.observed, surface))
          )
            unavailable.push(surface);
          else {
            if (a !== b) rustChanges.push(surface);
            if (direct !== prior) nativeChanges.push(surface);
          }
        }
        // A changed report alone cannot certify a recovered value. Keep the affected surfaces.
        const effects = controls.get(setting) ?? {
          typescript: 0,
          rust: 0,
          nativeRecovery: 0,
          pairs: 0,
          partial: 0,
        };
        effects.pairs++;
        const before = decisions.get(control.id);
        const after = decisions.get(id);
        if (!decisionPairs.has(setting) && before && after && before[0] !== after[0]) {
          decisionPairs.set(setting, { control: control.id, id });
          judgments.decision(setting, control, row, [before, after]);
        }
        if (unavailable.length > 0) effects.partial++;
        else {
          if (typescriptChanges.length > 0) effects.typescript++;
          if (rustChanges.length > 0) effects.rust++;
          if (nativeChanges.length > 0) effects.nativeRecovery++;
        }
        controls.set(setting, effects);
        emit("control", {
          setting,
          control: control.id,
          id,
          typescriptChanges,
          rustChanges,
          nativeChanges,
          unavailable,
        });
      }
      for (const [surface, typescript] of Object.entries(observed)) {
        const key = id + " " + surface;
        const rust = actual(row, surface);
        const native = replays.native.answer(row, surface);
        const same = rust === typescript;
        const bindingRoute = replays.binding.routes.get(key);
        const nativeRoute = replays.native.routes.get(key);
        if (!profile.select && (surface === "parse" || surface === "parseBare")) {
          if (bindingRoute === undefined) need(surface + " missing Rust dispatch");
          if (nativeRoute === undefined) need(surface + " missing native dispatch");
        }
        // Only a recorded refusal explains an empty writer field. A
        // missing replay or a successful parse still owes its own result.
        const writing = surface === "stringify" && writer !== undefined;
        const wireBlocked = writing && rust === "" && refused(actual(row, "parse"), decode);
        const nativeBlocked =
          writing && native === "" && refused(replays.native.answer(row, "parse"), decode);
        if (missingAnswer(native) && !nativeBlocked)
          need(surface + " missing Rust native recovery");
        const results = {
          id,
          surface,
          typescript,
          rust: same && native === rust ? undefined : rust,
          nativeRecovery: native === rust ? undefined : (native ?? null),
          bindingRoute,
          nativeRoute,
        };
        // Store a shared answer once, but count each real call independently.
        const judge = (
          compare: (answer: string) => "matched" | "differs" | "pending",
          compareNative = compare,
        ) => {
          const ts = compare(typescript);
          if (surface === "parse") compareScanner(ts, compare);
          const wire =
            rust === undefined || rust === ""
              ? "missing"
              : same && compareNative === compare
                ? ts
                : compareNative(rust);
          const direct =
            native === undefined || native === ""
              ? "missing"
              : native === rust
                ? wire
                : native === typescript && compareNative === compare
                  ? ts
                  : compareNative(native);
          corpus.typescript[ts]++;
          corpus.rust[wire]++;
          corpus.nativeRecovery[direct]++;
          return { typescript: ts, rust: wire, nativeRecovery: direct };
        };
        const status = skipped.has(p)
          ? "binding skipped"
          : rust === undefined || rust === ""
            ? wireBlocked
              ? "Rust stringify blocked by parse refusal"
              : "missing Rust answer"
            : native === undefined || native === ""
              ? nativeBlocked
                ? "Rust stringify blocked by parse refusal"
                : "missing native recovery"
              : same && native === rust
                ? "agreement"
                : "difference";
        const delivery = targetOf(surface);
        if (delivery !== undefined) {
          const target = canonical(delivery);
          const compare = (answer: string) => (answer === target ? "matched" : "differs");
          const nativeTarget = nativeReplacement ? target.replaceAll("�", "?") : target;
          const judgment = judge(
            compare,
            nativeTarget === target
              ? compare
              : (answer) => (answer === nativeTarget ? "matched" : "differs"),
          );
          // JSON cannot represent every canonical tag. Preserve the exact
          // comparison target when no matching arm can supply it.
          emit(status, {
            ...results,
            requiredRepairs: repairsOf(surface, delivery),
            judgment,
            expected:
              nativeTarget === target
                ? Object.values(judgment).includes("matched")
                  ? undefined
                  : target
                : { typescript: target, rust: nativeTarget, nativeRecovery: nativeTarget },
          });
          continue;
        }
        // Equal output can hide corruption when the writers received different values.
        if (surface.startsWith("stringify")) {
          if (writer && (wireBlocked || nativeBlocked)) {
            const ids = blocked.get(writer.value) ?? [];
            ids.push(id);
            blocked.set(writer.value, ids);
          }
          const targetsByRoute = {
            typescript: writerExpectation(writer, surface),
            rust: writerExpectation(targetFor(actual(row, "parse")), surface),
            nativeRecovery: writerExpectation(
              targetFor(replays.native.answer(row, "parse")),
              surface,
            ),
          };
          const checkWrite = (route: keyof typeof corpus, answer: string | undefined) => {
            if (
              (route === "rust" && wireBlocked) ||
              (route === "nativeRecovery" && nativeBlocked)
            ) {
              corpus[route].blocked++;
              return "blocked";
            }
            const target = targetsByRoute[route];
            const verdict = missingAnswer(answer)
              ? "missing"
              : target === undefined
                ? "pending"
                : answer === target
                  ? "matched"
                  : "differs";
            if (verdict === "missing" || verdict === "pending")
              need(route + " " + surface + " " + verdict);
            corpus[route][verdict]++;
            return verdict;
          };
          const judgment = {
            typescript: checkWrite("typescript", typescript),
            rust: checkWrite("rust", rust),
            nativeRecovery: checkWrite("nativeRecovery", native),
          };
          const shared =
            targetsByRoute.rust === targetsByRoute.typescript &&
            targetsByRoute.nativeRecovery === targetsByRoute.rust;
          emit(status, {
            ...results,
            judgment,
            expected: shared
              ? Object.values(judgment).includes("matched")
                ? undefined
                : targetsByRoute.typescript
              : targetsByRoute,
          });
          continue;
        }
        const check =
          expected !== undefined &&
          "value" in expected &&
          (surface === "parse" || surface === "parseBare" || surface === "repair");
        // Even a correct value leaves completion, cuts and requested reports unchecked.
        need(surface + (check ? " remaining fields" : " source expectation"));
        const judgment = judge((answer) => {
          if (!check) return "pending";
          const { content, decision } = judgeRecovery(answer, surface, expected, profile, decode);
          const sides = [
            answer === typescript && "TypeScript",
            answer === rust && "Rust",
            answer === native && "Rust native recovery",
          ];
          const side = sides.filter(Boolean).join(" and ") || "TypeScript scanner";
          emit(content, { id, surface, side });
          if (decision !== "unjudged") emit(decision, { id, surface, side });
          return decision === "wrong decision" ||
            content === "value differs" ||
            (content === "missing value" && decision === "expected refusal")
            ? "differs"
            : "pending";
        });
        emit(status, {
          ...results,
          judgment,
          checked: check
            ? "refusal" in expected
              ? "value and decision"
              : "value only"
            : "unjudged",
        });
      }
    }
    for (const entry of requiredRepairs) {
      emit("missing repair expectation", { entry });
      need("missing source expectation " + entry);
    }
    writerControls(writerBinary, emit, blocked);
    for (const [id, [p]] of required) {
      emit("missing comparison", { id, p });
      for (const [setting, control] of pairs.get(id) ?? [])
        emit("missing effect pair", { setting, control, id });
    }
    const judgedEffects = judgments.finish();
    for (const profile of header.profiles)
      for (const name of Object.keys(profile)) if (name !== "recover") settings.add(name);
    for (const name of FIXED_BY_BINDING) settings.delete(name); // checked by writerControls
    for (const name of missingRustControls)
      emit("capability gap", {
        name,
        rust: "counterpart required",
        typescript: directCalls.get(name)?.typescript ?? "untested",
      });
    for (const name of settings) {
      const effect = controls.get(name);
      const calls = directCalls.get(name);
      if (calls && !effect) {
        emit("direct controls", { name, calls, directCheck: directStreamControls[name] });
        continue;
      }
      if (!judgedEffects.has(name) && effect) need(name + " missing effect judgment");
      emit(effect && effect.partial === 0 ? "paired profiles" : "missing isolated profiles", {
        name,
        directCheck: directStreamControls[name],
        expectedDecisionChange: decisionPairs.get(name) ?? null,
        effects: judgedEffects.get(name),
        ...effect,
      });
    }
    for (const kind of [
      "capability gap",
      unjudged,
      "missing writer",
      "missing comparison",
      "missing effect pair",
      "missing effect answer",
      "missing TypeScript answer",
      "missing Rust answer",
      "binding skipped",
      "unjudged encoding",
      "missing isolated profiles",
    ]) {
      if (totals[kind] !== undefined) pending[kind] = totals[kind];
    }
    if (totals.input === undefined) need("missing corpus");
    const complete = Object.keys(pending).length === 0;
    writeFileSync(
      fd,
      buffer +
        JSON.stringify({
          kind: "summary",
          revision: replayRevision(),
          complete,
          pending,
          totals,
          corpus,
        }) +
        "\n",
    );
    console.log("conform: recovery evidence", path, { complete, pending, totals, corpus });
    return complete;
  } finally {
    closeSync(fd);
  }
}

function missingAnswer(answer: string | undefined) {
  return answer === undefined || answer === "";
}

// The runner can only stringify a successfully parsed root.
function refused(parseResult: string | undefined, decode: (text: string) => unknown) {
  if (parseResult === undefined || parseResult === "") return false;
  const parsed = decode(parseResult) as { ok?: boolean; failure?: { kind?: string } };
  return parsed.ok === false && typeof parsed.failure?.kind === "string";
}
