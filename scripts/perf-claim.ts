// SPDX-License-Identifier: Apache-2.0

/**
 * A `perf` message must give a numeric B/A ratio for its instruction comparison.
 *
 * `perf` claims speed, and history is never rewritten, so an unmeasured claim reads as measured to
 * every later reader (`scripts/AGENTS.md`: a `perf` commit cites the rows it claims, run on a
 * tree holding the commit). The type gets written by reflex before any run, and a guide rule read
 * hours earlier does not fire at that moment, so the check sits in the commit-msg hook.
 * Rust and TypeScript use different row names. Both print a ratio. Matching that token
 * checks the citation format only. A maintainer still has to verify the two jobs.
 */
export function uncitedPerfClaim(message: string): boolean {
  const subject = message.split("\n", 1)[0] ?? "";
  return (
    /^perf(?:\([^)]*\))?!?:/u.test(subject) && !/\bB\/A[ \t]*\d+(?:\.\d+)?\b(?!\.\w)/u.test(message)
  );
}
