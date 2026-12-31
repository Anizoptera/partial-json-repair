// SPDX-License-Identifier: Apache-2.0

// The gate records success. A full count records coverage even on failure. Keep the range and
// result together so the session and commit hook can distinguish missing work from findings.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";

const KINDS = {
  check: "a green `bun run check`",
  shapes: "`bun rust/bench/shapes.ts <commit before the batch>` over all shapes and calls",
  count: "a full `bun rust/bench/insn.ts` count (no row argument)",
} as const;
type Kind = keyof typeof KINDS;

const file = (kind: Kind) => `${process.env.TMPDIR ?? "/tmp"}/pjr-last-${kind}`;
const git = (args: string[]) => execFileSync("git", args, { encoding: "utf8" }).trim();

// Both read the live tree. Only a run on committed inputs identifies a revision. The gate stamps when
// green, the shapes whenever they were counted: what they found is for the reader of their list.
export function stamp(kind: "check" | "shapes"): void {
  if (git(["status", "--porcelain", "--untracked-files=no"]) === "")
    writeFileSync(file(kind), git(["rev-parse", "HEAD"]) + "\n");
}

// Only these modifiers preserve both revisions, the standard rows and the rival comparisons.
// Fail closed for a new mode until its coverage is known.
export function fullComparison(
  snapshot: boolean,
  rows: readonly string[],
  args: readonly string[],
): boolean {
  return (
    snapshot &&
    rows.length === 0 &&
    args.every((arg) => !arg.startsWith("--") || arg === "--extended" || arg === "--floors")
  );
}

export function recordComparison(
  at: string,
  base: string,
  status: "failed" | "cycles" | "pass",
): void {
  writeFileSync(file("count"), `${at} ${base} ${status}\n`);
}

const record = (kind: Kind) => {
  const [at = "", base = "", status = ""] = existsSync(file(kind))
    ? readFileSync(file(kind), "utf8").trim().split(" ")
    : [];
  return { at, base, status };
};

/** The commit whose whole tree last passed `bun run check`. */
export const checkedCommit = (): string => record("check").at;

const validComparison = (base: string, status: string) =>
  base !== "" && ["pass", "failed", "cycles"].includes(status);

export function comparisonNotice(at: string, base: string, status: string): string[] {
  if (!validComparison(base, status))
    return [
      "  Previous count coverage and outcome unknown. Pass the commit before the batch explicitly.",
    ];
  if (status === "pass") return [];
  return [
    `  Last count (${status}). Review without rebuilding with \`bun rust/bench/insn.ts --cached=${at.slice(0, 10)} ${base.slice(0, 10)}\`. Check flagged rows in rust/ROADMAP.md. Keep the original base for fixes. Coverage alone clears no loss.`,
  ];
}

// Older stamps could come from a one-sided or build-only run. Never infer a base from them.
export function lastComparison() {
  const { at, base, status } = record("count");
  if (!validComparison(base, status)) return undefined;
  try {
    git(["merge-base", "--is-ancestor", at, "HEAD"]);
    return { at, base, status };
  } catch {
    return undefined;
  }
}

/**
 * A Rust source with every comment and all layout outside literals removed: what an instruction
 * count can see. Why: a comment, a doc line or a Markdown guide under `rust/crates` changes no
 * instruction, yet counting such commits as owing a full count sent sessions into minutes-long
 * all-core counts that could only print B/A 1.000. A lexer, never a regex: `//` inside a string,
 * a raw string's `#` fence, nested block comments and a lifetime's lone `'` all need context.
 */
export function rustCode(src: string): string {
  let out = "";
  let i = 0;
  const n = src.length;
  while (i < n) {
    const c = src[i] ?? "";
    const next = src[i + 1] ?? "";
    if (c === "/" && next === "/") {
      while (i < n && src[i] !== "\n") i++;
    } else if (c === "/" && next === "*") {
      let depth = 0;
      do {
        if (src.startsWith("/*", i)) {
          depth++;
          i += 2;
        } else if (src.startsWith("*/", i)) {
          depth--;
          i += 2;
        } else i++;
      } while (depth > 0 && i < n);
    } else if (/\s/u.test(c)) {
      i++;
    } else if (
      c === "r" &&
      /^r#*"/u.test(src.slice(i, i + 258)) &&
      // `r"…"` or a raw byte string `br"…"`; any other word character before `r` makes it a name.
      (!/\w/u.test(src[i - 1] ?? "") || (src[i - 1] === "b" && !/\w/u.test(src[i - 2] ?? "")))
    ) {
      const hashes = /^r(#*)"/u.exec(src.slice(i, i + 258))?.[1] ?? "";
      const close = `"${hashes}`;
      const end = src.indexOf(close, i + 2 + hashes.length);
      const stop = end === -1 ? n : end + close.length;
      out += src.slice(i, stop);
      i = stop;
    } else if (c === '"') {
      let j = i + 1;
      while (j < n && src[j] !== '"') j += src[j] === "\\" ? 2 : 1;
      out += src.slice(i, j + 1);
      i = j + 1;
    } else if (c === "'") {
      // A char literal closes within one (possibly escaped) character; a lifetime never closes.
      const escaped = next === "\\";
      const codePoint = String.fromCodePoint(src.codePointAt(i + 1) ?? 0);
      const close = escaped ? src.indexOf("'", i + 3) : i + 1 + codePoint.length;
      if (escaped || src[close] === "'") {
        out += src.slice(i, close + 1);
        i = close + 1;
      } else {
        out += c;
        i++;
      }
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

/** Whether `commit` changes compiled Rust code (anything a count could see) under the crate paths. */
function changesCode(commit: string): boolean {
  const files = git([
    "diff-tree",
    "--no-commit-id",
    "--name-only",
    "-r",
    `${commit}^`,
    commit,
    "--",
    ...countedPaths(),
  ])
    .split("\n")
    .filter(Boolean);
  const blob = (rev: string, path: string) => {
    try {
      // A file the commit adds or deletes is in one of the two only: no message for that.
      return execFileSync("git", ["show", `${rev}:${path}`], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      });
    } catch {
      return "";
    }
  };
  return files.some(
    (path) =>
      !path.endsWith(".md") &&
      (!path.endsWith(".rs") ||
        rustCode(blob(`${commit}^`, path)) !== rustCode(blob(commit, path))),
  );
}

const CRATE_PATHS = ["rust/crates", "rust/Cargo.toml"];

/**
 * The paths whose change an instruction count can see: every crate the bench compiles (the
 * transitive `path = "…"` dependencies of `rust/bench/Cargo.toml`), each crate's `src/`,
 * `build.rs` and manifest only, plus the workspace manifest that sets the release profile. Why:
 * the conformance runner, bindings and every crate's `tests/` are never in the bench binary, yet
 * counting all of `rust/crates` made a runner-only commit demand a minutes-long all-core count.
 * Derived from the manifests so a new dependency is counted without editing a list here; a
 * `path =` naming a file (a `[[test]]` target) is skipped because no `Cargo.toml` sits there.
 */
export function countedPaths(): string[] {
  const root = git(["rev-parse", "--show-toplevel"]);
  const crates = new Set<string>();
  const visit = (dir: string): void => {
    const manifest = readFileSync(join(root, dir, "Cargo.toml"), "utf8");
    for (const [, path] of manifest.matchAll(/\bpath\s*=\s*"([^"]+)"/gu)) {
      const next = relative(root, join(root, dir, path ?? ""));
      if (crates.has(next) || !existsSync(join(root, next, "Cargo.toml"))) continue;
      crates.add(next);
      visit(next);
    }
  };
  visit("rust/bench");
  return [
    "rust/Cargo.toml",
    ...[...crates].flatMap((c) => [`${c}/src`, `${c}/build.rs`, `${c}/Cargo.toml`]),
  ];
}

const ADVICE: Record<Kind, string> = {
  check: "Use focused tests until then. Run the gate separately from the count.",
  // Rows hold the inputs somebody thought of: a loop that copied 64 KB for every few bytes of lines of
  // mixed kinds passed all of them.
  shapes:
    "Run it NOW if a reader changed: no benchmark row shows what a change costs a shape of text nobody listed. Fix each line under WORSE before the next reader change.",
  count:
    "Pending engine, caller or answer edits? Compare with `bun scripts/rust/cpus.ts here` now. A full count blocks builds through the last rival.",
};

/** What a commit of crate code is told: no record can cover it yet. */
export const SHAPES_DUE = `cover this commit with ${KINDS.shapes}. ${ADVICE.shapes}`;

/** A completed comparison may leave a finding even when no new commit needs measuring. */
export function owed(): string[] {
  return (Object.keys(KINDS) as Kind[]).flatMap((kind) => {
    const { at, base, status } = record(kind);
    if (!at)
      return [
        `  No record of ${KINDS[kind]}. ${kind === "check" ? "Check the settled tree." : "Pass the commit before the batch as the base."}`,
      ];
    const review = kind === "count" ? comparisonNotice(at, base, status) : [];
    if (kind === "count" && !validComparison(base, status)) return review;
    let commits: string[];
    try {
      git(["merge-base", "--is-ancestor", at, "HEAD"]);
      commits = git(["rev-list", "--abbrev-commit", `${at}..HEAD`, "--", ...CRATE_PATHS])
        .split("\n")
        .filter(Boolean);
      // The gate reads guides, comments and every crate (steering, lint, the conformance runner), so
      // every crate commit owes it; the other two see only the code the bench compiles.
      if (kind !== "check") commits = commits.filter((commit) => changesCode(commit));
    } catch {
      return [
        `  No usable record of ${KINDS[kind]} in this history. Check the original batch range.`,
      ];
    }
    if (commits.length > 0)
      review.push(
        `  After the batch settles, cover ${commits.length} crate commit(s) since ${at.slice(0, 10)} with ${KINDS[kind]}. ${ADVICE[kind]}`,
      );
    return review;
  });
}
