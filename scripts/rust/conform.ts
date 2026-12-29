#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Replays the live corpus through the Rust runner and PRINTS where Rust and TypeScript answer
 * differently. Missing evidence and unreadable repair text fail even when both writers agree.
 *
 * Why differences never fail (maintainer ruling): each package picks its own fastest defaults, and
 * Rust never conforms to TypeScript; agreement is owed only under the same explicit settings.
 * Until every Rust case reaches its physical floor, each route takes its fastest reading (HLD P3),
 * and a difference is information for the later canonical choice; a gate failing on it forced Rust
 * to copy TypeScript answers (one `?` per malformed byte in Rust turned the whole gate red). The
 * matching ids are kept in `rust/target`, so the run first names rows that matched on this
 * machine's last run: read those as "what changed", never as a defect to fix by matching. A pinned old corpus was the earlier design;
 * it stopped working once Rust emitted fields the old recording lacked, and replaying a contract
 * TypeScript no longer holds measures nothing a caller gets.
 *
 * A profile the binding refuses never reaches Rust. Group differing fields with `--clusters`
 * and inspect complete pairs with `--only` before assigning a cause.
 */
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { encodeEngineConfiguration } from "../../rust/js-adapters/src/engine-configuration";
import { resolveOptions } from "../../src/options";
import { featuresOf } from "../corpus/profile";
import { contractHeader } from "../corpus/selectors";
import { scratchDir } from "../scratch";
import { checkTransfer, rustExecutables } from "./transfer";
import { checkWriters } from "./writers";
import { readReplay } from "./replay";
import type { Replay } from "./replay";
import type { Row } from "../corpus/record";

/** Matching `id surface` lines of the last full run. Build output: `cargo.ts` purges it with the tree. */
const BASELINE = "rust/target/conform-matched.txt";

if (process.argv.includes("--help")) {
  console.log(
    "usage: bun scripts/rust/conform.ts [--only <row id>...] [--clusters] [--gaps <file>] [--writers]\nWithout --only it replays the whole corpus, which takes minutes.",
  );
  process.exit(0);
}
const clusters = process.argv.includes("--clusters");
const witness = "conformance: designated witness unmatched for ";
// `--only <id>...`: replay only rows whose id IS an argument or one of its profiles (`s207` takes
// `s207` and every `s207#<profile>`; exact ids, never a prefix: `s28` is seed 28, not s280-s289),
// print the seeds it matched and every difference, and leave the matched-rows baseline untouched:
// a filtered run must never erase what the full run proved. One row replays in seconds.
const onlyAt = process.argv.indexOf("--only");
const gapAt = process.argv.indexOf("--gaps");
const gapPath = gapAt < 0 ? undefined : process.argv[gapAt + 1];
if (
  gapAt >= 0 &&
  (gapPath === undefined ||
    gapPath === "" ||
    gapPath.startsWith("--") ||
    onlyAt >= 0 ||
    existsSync(gapPath))
)
  throw new Error("Use --gaps <new.jsonl> without --only. Existing reports are never overwritten.");
const only =
  onlyAt < 0
    ? undefined
    : process.argv
        .slice(onlyAt + 1)
        .filter((a) => !a.startsWith("--"))
        // `s280,s307` names two rows as `s280 s307` does; read as one id it matched nothing.
        .flatMap((a) => a.split(","))
        .filter((a) => a !== "");
if (only?.length === 0) throw new Error("conform: --only needs at least one row id");
// Whether this run replays the row `id` (`s207` or one of its profiles `s207#…`). The replay filter
// and the agreement table both use it: counting rows a narrowed run never replayed
// reported every kind as missing ("0 of 2003").
const replayed = (id: string): boolean =>
  only === undefined || only.some((want) => id === want || id.startsWith(`${want}#`));

// Why printed at all: a Rust-TypeScript difference read as a defect made agents plan Rust work to copy
// TypeScript defaults, which the per-package default ruling forbids.
const READING_RULE =
  "conform: recorded profiles use binding settings. Skipped rows are untested. Check --only <seed>, trace the requested option and test ordinary Rust text and byte calls directly. Judge by caller harm. Never change defaults to match the recording.";

// A local edit or moving HEAD prevents pairing with committed counters.
// Still keep the answers for diagnosis, without claiming a revision.
function cleanRevision() {
  const git = spawnSync(
    "git",
    ["status", "--porcelain=v2", "--branch", "--untracked-files=normal"],
    { encoding: "utf8" },
  );
  if (git.status !== 0) return undefined;
  const lines = git.stdout.trimEnd().split("\n");
  if (lines.some((line) => !line.startsWith("# "))) return undefined;
  return lines.find((line) => line.startsWith("# branch.oid "))?.split(" ")[2];
}
const revision = gapPath === undefined ? undefined : cleanRevision();
using scratch = scratchDir("pjr-rust-conform-");
const dir = scratch.path;
{
  const path = join(dir, "contract.jsonl");
  const matchedPath = join(dir, "matched.txt");
  const mode = gapPath === undefined ? "--out" : "--comparisons";
  const record = spawnSync("bun", ["scripts/corpus/record.ts", mode, path], {
    stdio: "inherit",
  });
  if (record.status !== 0) throw new Error("conform: recording the live corpus failed");
  if (only !== undefined) {
    // Line 1 is the profile header every row needs; keep it.
    const [header, ...rows] = readFileSync(path, "utf8")
      .split("\n")
      .filter((l) => l !== "");
    const picked = rows.filter((row) => replayed((JSON.parse(row) as { id: string }).id));
    const seeds = new Set(
      picked.map((row) => (JSON.parse(row) as { id: string }).id.split("#")[0]),
    );
    const missed = only.filter((want) => !seeds.has(want));
    // A narrowed run is read as a verdict on the rows the caller MEANT; an argument matching no seed
    // otherwise vanishes and the run prints clean for a smaller set.
    if (missed.length > 0)
      throw new Error(`conform: --only takes exact seed ids; no rows for ${missed.join(", ")}`);
    console.log(`conform: --only selected ${picked.length} rows of ${[...seeds].join(" ")}`);
    writeFileSync(path, `${[header, ...picked].join("\n")}\n`);
  }
  const build = spawnSync(
    "bun",
    [
      "scripts/rust/cargo.ts",
      "build",
      "--profile",
      "conform",
      "--manifest-path",
      "rust/Cargo.toml",
      "-p",
      "conformance",
      "--message-format=json-render-diagnostics",
    ],
    { stdio: ["ignore", "pipe", "inherit"], encoding: "utf8" },
  );
  if (build.status !== 0) throw new Error("conform: building the conformance runner failed");
  const binaries = rustExecutables(build.stdout);
  const conformance = binaries.get("conformance");
  const transfer = binaries.get("transfer");
  if (conformance === undefined || transfer === undefined)
    throw new Error("conform: Cargo did not return both conformance executables");
  // Each header profile's options as the binding encoder writes them, so the runner reads options
  // through the binding's own decoder and never maps them by hand; resolved exactly as
  // `observeEngine` resolves them for the live comparison.
  const wiresPath = join(dir, "wires.jsonl");
  const contract = readFileSync(path, "utf8");
  const header = contractHeader(contract);
  const skipped = new Map<number, string>();
  writeFileSync(
    wiresPath,
    header.profiles
      .map((profile, p) => {
        const { summary: _summary, view: _view, ...settings } = featuresOf(profile);
        const fragments = profile.fragments !== undefined && profile.fragments !== false;
        const encoded = encodeEngineConfiguration(
          resolveOptions(settings, undefined, undefined, fragments),
        );
        if ("unsupported" in encoded) skipped.set(p, encoded.unsupported);
        return JSON.stringify(
          "unsupported" in encoded
            ? { unsupported: encoded.unsupported }
            : { wire: Buffer.from(encoded).toString("hex") },
        );
      })
      .join("\n") + "\n",
  );
  const routes = (target: string) => {
    const calls = new Map<string, string>();
    for (const line of readFileSync(target + ".routes", "utf8").split("\n")) {
      if (!line) continue;
      const split = line.lastIndexOf(" ");
      const key = line.slice(0, split);
      if (split < 1 || calls.has(key) || split === line.length - 1)
        throw new Error(
          "Missing or repeated parse route for " + key + ". Check reader entry markers.",
        );
      calls.set(key, line.slice(split + 1));
    }
    return calls;
  };
  const replay = async (route: "binding" | "native") => {
    const target = route === "binding" ? matchedPath : join(dir, "native.txt");
    const child = Bun.spawn([conformance, path, wiresPath], {
      env: {
        ...process.env,
        CONFORM_SURVEY: "1",
        CONFORM_MATCHED: target,
        CONFORM_NATIVE_RECOVERY: route === "native" ? "1" : undefined,
        CONFORM_ROUTES: gapPath === undefined ? undefined : target + ".routes",
      },
      stderr: "inherit",
    });
    const output = await new Response(child.stdout).text();
    if ((await child.exited) !== 0 || !existsSync(target))
      throw new Error(
        "conform: replay failed. Check runner diagnostics. Previous comparison unchanged.",
      );
    const lines = output.split("\n");
    const results = readReplay(route, readFileSync(target, "utf8"), lines);
    return {
      ...results,
      lines,
      routes: gapPath === undefined ? new Map<string, string>() : routes(target),
    };
  };
  const [binding, native] = await Promise.all([
    replay("binding"),
    gapPath === undefined ? undefined : replay("native"),
  ]);
  const { lines, matches: keys, changes } = binding;
  if (clusters) printClusters(lines, changes);
  else if (only === undefined) {
    // A full run differs on thousands of rows; their blocks (header, recorded, actual) would bury the
    // summary, so only the other lines print, and `--only <seed>` shows a row in full.
    // Keep missing witnesses. The agreement table omits verbs, input forms and deliveries.
    const kept = lines.filter(
      (line, i) =>
        !line.startsWith("  recorded: ") &&
        !line.startsWith("  actual:   ") &&
        !(lines[i + 1] ?? "").startsWith("  recorded: "),
    );
    process.stdout.write(kept.join("\n"));
  } else {
    // A filtered run can omit the designated example even when every selected row matches.
    const kept = lines.filter((line) => !line.startsWith(witness));
    const folded = lines.length - kept.length;
    process.stdout.write(kept.join("\n"));
    if (folded > 0)
      console.log(
        `conform: omitted ${String(folded)} unmatched coverage witnesses. Run without --only for all corpus witnesses.`,
      );
  }
  valueCandidates(changes);
  coverage(keys, header);
  const present = new Set<string>();
  const observations = function* () {
    for (const line of contract.trimEnd().split("\n").slice(1)) {
      const row = JSON.parse(line) as Row;
      present.add(row.id);
      yield row;
    }
  };
  const scope =
    only === undefined || process.argv.includes("--writers")
      ? "require-writes"
      : "allow-stream-only";
  const batch = gapPath === undefined ? undefined : Array.from(observations());
  const readable = checkWriters(batch ?? observations(), binding.answer, parseSide, scope);
  if (!binding.valid || native?.valid === false)
    throw new Error("conform: conflicting replay evidence. Baseline and gap report unchanged.");
  if (!readable) process.exitCode = 1;
  if (gapPath !== undefined && batch && native !== undefined) {
    const { writeGaps } = await import("./gaps");
    const stream = binaries.get("stream_controls");
    const writer = binaries.get("writer_controls");
    if (writer === undefined || writer === "")
      throw new Error("Missing native writer_controls executable");
    if (stream === undefined || stream === "")
      throw new Error("Missing native stream_controls executable");
    const complete = await writeGaps(
      gapPath,
      header,
      batch,
      { binding, native },
      skipped,
      stream,
      writer,
      (text) => JSON.parse(unmark(text, true)) as Json,
      () => (revision !== undefined && revision === cleanRevision() ? revision : undefined),
    );
    if (!complete) process.exitCode = 1;
  }
  if (readable && only === undefined && gapPath === undefined) report(keys, present);
  console.log(READING_RULE);
  if (only === undefined) await checkTransfer(transfer);
}

/**
 * Compares this run's matching rows with the baseline and prints what changed. A row counts as
 * lost only while the corpus still holds it: a seed TypeScript removed is no change.
 */

function report(matched: Set<string>, present: Set<string>): void {
  const lines = (text: string): string[] => text.split("\n").filter((line) => line !== "");
  // Compare IDs because the runner also derives surfaces absent from the recording.
  const before = existsSync(BASELINE) ? lines(readFileSync(BASELINE, "utf8")) : undefined;
  const lost = (before ?? []).filter(
    (key) => present.has(key.split(" ")[0] ?? "") && !matched.has(key),
  );
  if (lost.length > 0) {
    console.log(
      `conform: ${lost.length} rows matched on the last run and have no match now (changed or skipped):`,
    );
    for (const key of lost.slice(0, 50)) console.log(`  ${key}`);
  }
  writeFileSync(BASELINE, `${[...matched].toSorted().join("\n")}\n`);
  // How many rows differ per surface is the runner's own `<surface> N of M match` table above;
  // a second count here would be a second, drifting copy of it.
  const known = new Set(before);
  const gained = [...matched].filter((key) => !known.has(key)).length;
  console.log(
    before === undefined
      ? `conform: no baseline on this machine; recorded ${matched.size} matching rows`
      : `conform: ${lost.length} lost, ${gained} gained`,
  );
}

/**
 * Count whole matching answers against selected observations. The denominator includes
 * skipped profiles. A different field or a binding refusal can affect many entries.
 */
function coverage(matched: Set<string>, header: ReturnType<typeof contractHeader>): void {
  const judged = Object.entries(header.coverage.exercised)
    .map(([entry, all]) => {
      const keys = all.filter((key) => replayed(key.slice(0, key.indexOf(" "))));
      const missed = keys.filter((key) => !matched.has(key));
      return { entry, total: keys.length, missed };
    })
    .filter(({ total }) => total > 0);
  const gaps = judged
    .filter(({ missed }) => missed.length > 0)
    .toSorted(
      (a, b) => (a.total - a.missed.length) / a.total - (b.total - b.missed.length) / b.total,
    );
  const agreed = judged.length - gaps.length;
  console.log(
    `conform: REPLAY AGREEMENT: ${agreed} entries matched on all selected observations. ${gaps.length} have differences or skipped rows. Counts include skips in the denominator. Both packages can agree on a wrong answer. Check the source and vary one setting on the same input.`,
  );
  for (const { entry, total, missed } of gaps) {
    const seeds = [...new Set(missed.map((key) => key.split(/[# ]/u)[0]))];
    console.log(
      `  ${entry}: ${total - missed.length} of ${total}  ${seeds.slice(0, 12).join(" ")}${seeds.length > 12 ? " ..." : ""}`,
    );
  }
}

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

/**
 * Field-level signature of one difference: each JSON path (array indexes collapsed to `[]`) where
 * the two sides disagree. A shared signature locates fields but cannot identify the cause.
 */
function signature(recorded: Json, actual: Json, at: string, out: Set<string>): void {
  if (recorded === actual) return;
  if (isObject(recorded) && isObject(actual)) {
    for (const key of new Set([...Object.keys(recorded), ...Object.keys(actual)])) {
      const path = `${at}.${key}`;
      if (!Object.hasOwn(actual, key)) out.add(`missing ${path}`);
      else if (Object.hasOwn(recorded, key)) {
        signature(recorded[key] ?? null, actual[key] ?? null, path, out);
      } else {
        out.add(`extra ${path}`);
      }
    }
    return;
  }
  if (Array.isArray(recorded) && Array.isArray(actual)) {
    if (recorded.length !== actual.length) out.add(`length ${at}[]`);
    for (let i = 0; i < Math.min(recorded.length, actual.length); i++) {
      signature(recorded[i] ?? null, actual[i] ?? null, `${at}[]`, out);
    }
    return;
  }
  out.add(`value ${at}`);
}

function isObject(value: Json): value is { [key: string]: Json } {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Canonical text marks values JSON cannot spell with `#` outside strings (`#undef`, `#exact:1.0`,
 * `#np{`; `scripts/corpus/canonical.ts`). Each becomes a JSON string, and an object's prototype tag
 * a `"#proto"` member, so a marker difference clusters as an ordinary value difference instead of
 * making the whole row unparsable and hiding what else differs.
 */
function unmark(text: string, distinguishTags = false): string {
  let out = "";
  let inString = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i] ?? "";
    if (inString) {
      out += c;
      if (c === "\\") out += text[++i] ?? "";
      else if (c === '"') inString = false;
      continue;
    }
    if (c === '"') {
      inString = true;
      // Escape literal "#exact:0" only at an opening quote. Escaped quotes
      // inside repaired JSON text must leave its contents untouched.
      out += distinguishTags && text[i + 1] === "#" ? '"#' : '"';
      continue;
    }
    if (c !== "#") {
      out += c;
      continue;
    }
    let end = i + 1;
    while (end < text.length && !",]}{ \n".includes(text[end] ?? ",")) end++;
    const tag = text.slice(i, end);
    if (text[end] === "{") {
      out += text[end + 1] === "}" ? `{"#proto":"${tag}"` : `{"#proto":"${tag}",`;
      end++;
    } else out += JSON.stringify(tag);
    i = end - 1;
  }
  return out;
}

function parseSide(text: string): Json | undefined {
  try {
    return JSON.parse(unmark(text)) as Json;
  } catch {
    return undefined;
  }
}

function printClusters(lines: string[], changes: Replay["changes"]): void {
  const groups = new Map<string, { count: number; ids: string[] }>();
  for (const pair of changes.values()) {
    const { id, surface } = pair;
    const recorded = parseSide(pair.recorded);
    const actual = parseSide(pair.actual);
    const parts = new Set<string>();
    if (pair.actual === "") parts.add("no Rust observation");
    else if (recorded === undefined || actual === undefined) parts.add("unparsable canonical text");
    else signature(recorded, actual, "", parts);
    const key = `${surface}: ${[...parts].toSorted().join(" | ")}`;
    const group = groups.get(key) ?? { count: 0, ids: [] };
    group.count++;
    if (group.ids.length < 3) group.ids.push(id);
    groups.set(key, group);
  }
  const sorted = [...groups].toSorted((a, b) => b[1].count - a[1].count);
  for (const [key, { count, ids }] of sorted) console.log(`${count}\t${key}\t(${ids.join(", ")})`);
  // Printed here, not in an AGENTS.md: these rules matter only while this output is on screen.
  if (sorted.length > 0)
    console.log(
      "Open example pairs with --only <seed>. Rank by caller harm. A shared field or a large count proves no shared cause.",
    );
  for (const line of lines)
    if (
      (line.startsWith("conformance: ") && (only === undefined || !line.startsWith(witness))) ||
      /^  \w+\s+\d+ of \d+ match$/u.test(line)
    )
      console.log(line);
}

/**
 * Group differences in outcome fields separately from detailed report changes. A
 * refusal, completion or damage difference matters even when the value is identical.
 */
function valueCandidates(changes: Replay["changes"]): void {
  // Markers (`#exact:`, `#-0`, `#undef`, `#np{`) become strings through `unmark`, never stripped:
  // stripping `#exact:` parsed `9007199254740993` to the same double as a rounded answer and hid
  // a lost-precision wrong value (s33), and `#-0` made the row unparsable.
  const valueOf = (text: string): string | undefined => {
    const read = parseSide(text);
    return read === undefined ? undefined : answerOf(read);
  };
  const answerOf = (read: Json): string => {
    const answer = (one: Record<string, Json> | undefined): string => {
      const failure = one?.failure as Record<string, Json> | undefined;
      const recovered = failure?.recovered as Record<string, Json> | undefined;
      // Only this summary folds replacement characters. The full pairs keep the original
      // spelling. A refusal with the same value still needs review.
      const value = JSON.stringify(one?.value ?? recovered?.value ?? null).replaceAll(
        "\uFFFD",
        "?",
      );
      // Damage reported as clean can show up only outside the value, for example
      // `complete: true` on cut input, or an empty report where the other
      // side reports damage. Only these two coarse facts are compared; repair kinds and offsets
      // legitimately differ between packages and would bury the list in report-only rows.
      const source = recovered ?? one;
      const complete =
        source?.complete === undefined ? "" : ` complete=${JSON.stringify(source.complete)}`;
      // A capped report keeps its `counts` while dropping entries (`entriesComplete: false`), so
      // counts decide when present; reading entries alone called a capped report clean (s63).
      const diagnostics = one?.diagnostics as Record<string, Json> | undefined;
      const counts = diagnostics?.counts as Record<string, number> | undefined;
      const lists = [diagnostics?.repairs, diagnostics?.errors];
      const damaged =
        diagnostics === undefined
          ? ""
          : ` damage=${String(counts === undefined ? lists.some((list) => Array.isArray(list) && list.length > 0) : Object.values(counts).some((n) => n > 0))}`;
      const facts = `${value}${complete}${damaged}`;
      return failure === undefined ? facts : `refused ${facts}`;
    };
    // `many` and the stream surfaces answer one result per root or per feed: EVERY one is
    // compared, because a wrong value in the second root of a batch was invisible when only the
    // first was read.
    return Array.isArray(read)
      ? `[${read.map((one) => answer(one as Record<string, Json>)).join(", ")}]`
      : answer(read as Record<string, Json>);
  };
  type Pair = { routes: Set<string>; shown: string };
  // Both answers around their first differing character: a fixed-length head once printed two identical lines for
  // s99, whose difference (`complete`) sat past the cut, so the row read as no difference at all.
  const divergence = (a: string, b: string): string => {
    let at = 0;
    while (at < a.length && a[at] === b[at]) at++;
    const from = Math.max(0, at - 60);
    const cut = (s: string) => `${from > 0 ? "…" : ""}${s.slice(from, at + 140)}`;
    return `      recorded ${cut(a)}\n      actual   ${cut(b)}`;
  };
  const bySeed = new Map<string, Map<string, Pair>>();
  // Rows whose canonical answer this summary cannot read, kept distinct from absent outputs.
  const unread = new Map<string, Set<string>>();
  const note = (seedId: string, route: string, a: string, b: string) => {
    const seed = bySeed.get(seedId) ?? new Map<string, Pair>();
    bySeed.set(seedId, seed);
    const pair = seed.get(`${a}\u0000${b}`);
    if (pair) pair.routes.add(route);
    else seed.set(`${a}\u0000${b}`, { routes: new Set([route]), shown: divergence(a, b) });
  };
  // A stream's `fed` (items per feed) and `ended` (items `end` returns) rows are ONE delivery: a
  // match handed out at `feed` on one side and at `end` on the other is the same value at another
  // time, and comparing the rows apart listed it as a value missing from `ended` (s296: every
  // `#chunks-select*` row). So the value compared is every item delivered, in order; when it agrees,
  // a difference may be timing or metadata. The runner prints only differing rows, so a missing
  // half matched, and the present half alone then gives the same verdict as the pair.
  const streams = new Map<
    string,
    { seedId: string; profile: string; fed?: [string, string]; ended?: [string, string] }
  >();
  const shifted = new Set<string>();
  for (const { id, surface, recorded, actual } of changes.values()) {
    const seedId = id.split("#", 1)[0] ?? id;
    const profile = id.slice(seedId.length);
    // The Rust runner emits an empty field when an earlier refusal prevents a derived
    // observation such as stringify. An empty field is different from JSON null.
    if (actual === "") {
      note(seedId, `${profile} ${surface}`.trim(), recorded, "(no Rust observation)");
      continue;
    }
    if (surface === "fed" || surface === "ended") {
      const held = streams.get(id) ?? { seedId, profile };
      held[surface] = [recorded, actual];
      streams.set(id, held);
      continue;
    }
    const [a, b] = [valueOf(recorded), valueOf(actual)];
    if (a === undefined || b === undefined)
      unread.set(surface, (unread.get(surface) ?? new Set<string>()).add(seedId));
    else if (a !== b) {
      // Every differing profile and surface, so a reader sees WHICH routes differ before blaming one reader: one example row hid that s294 differed on every non-copy route.
      const route = profile === "" ? surface : `${profile} ${surface}`;
      // Rows are grouped by their distinct (recorded, actual) pair, and EACH pair is printed: one example per seed let
      // a seed be classed from one of its ten differing rows while its other rows held a wrong value (s201).
      note(seedId, route, a, b);
    }
  }
  for (const { seedId, profile, fed, ended } of streams.values()) {
    // Each side's items in delivery order: every feed's items, then `end`'s. A half the runner did
    // not print matched, so it stands in as empty on both sides.
    const delivered = (side: 0 | 1): Json[] | undefined => {
      const feeds = fed === undefined ? [] : parseSide(fed[side]);
      const last = ended === undefined ? [] : parseSide(ended[side]);
      if (!Array.isArray(feeds) || !Array.isArray(last)) return undefined;
      return [...feeds.flatMap((items) => (Array.isArray(items) ? items : [items])), ...last];
    };
    const [x, y] = [delivered(0), delivered(1)];
    if (x === undefined || y === undefined) {
      unread.set("fed+ended", (unread.get("fed+ended") ?? new Set<string>()).add(seedId));
      continue;
    }
    const [a, b] = [answerOf(x), answerOf(y)];
    if (a === b) {
      shifted.add(seedId);
    } else {
      note(seedId, `${profile} delivered`, a, b);
    }
  }
  if (bySeed.size === 0 && unread.size === 0 && shifted.size === 0) return;
  process.stdout.write(
    `conform: VALUE DIFFERENCES (${bySeed.size} seeds). Summary compares value, refusal presence, completion and reported damage where present. It folds U+FFFD to ? and joins feed and end in delivery order. Inspect --only <seed> for exact pairs, paths, kinds, offsets and timing. Retained prefix rows exercise whole input. Test live views and stops separately.\n`,
  );
  for (const [seed, pairs] of bySeed) {
    process.stdout.write(`  ${seed}: ${pairs.size} distinct answer pair(s)\n`);
    for (const { routes, shown } of pairs.values()) {
      const listed = [...routes].slice(0, 12).join(", ");
      const more = routes.size > 12 ? ` +${routes.size - 12} more` : "";
      process.stdout.write(`    on ${routes.size} routes (${listed}${more})\n${shown}\n`);
    }
  }
  if (shifted.size > 0)
    process.stdout.write(
      `  STREAM DETAILS (same summarized delivery, timing or other fields may differ): ${[...shifted].join(" ")}\n`,
    );
  for (const [surface, seeds] of unread)
    process.stdout.write(
      `  UNREAD ${surface}: ${seeds.size} seeds this census cannot parse (${[...seeds].slice(0, 20).join(" ")}${seeds.size > 20 ? " ..." : ""}); read them with --only <seed>\n`,
    );
}
