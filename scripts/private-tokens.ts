// SPDX-License-Identifier: Apache-2.0

/**
 * Stops private names from entering this PUBLIC repository's commits: file content and messages.
 *
 * Every tracked file and every commit message is published, and history is never rewritten, so a
 * private project name, local path or host detail that lands in a commit stays public for good. The
 * rule ("never commit private names") was prose only, and prose fails exactly where it matters: an
 * agent drafting a plan line names the caller it is thinking about. Reading the diff afterwards is
 * the same author re-reading their own words, which is the check that already missed it.
 *
 * The token list itself is private, so it lives in the gitignored `.private/leak-tokens` (one
 * case-insensitive token per line, `#` comments), never in this file. A checkout without it (a
 * contributor, CI) has nothing private to leak and the check passes: CI publishes nothing that the
 * local commit did not already publish, so the local hooks are the only place this can stop a leak.
 * Substring match, not word match: the leaks are local paths and compound names (`<project>-data`), where a
 * word boundary would miss the token inside a longer word.
 */
import { readFileSync } from "node:fs";

/** Where the maintainer keeps the tokens; read relative to the repository root the hooks run in. */
export const TOKENS_FILE = ".private/leak-tokens";

/** The configured tokens, lower-cased; empty when the file is absent (nothing private to leak). */
export const privateTokens = (file = TOKENS_FILE): readonly string[] => {
  let text: string;
  try {
    text = readFileSync(file, "utf8");
  } catch {
    return [];
  }
  return text
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("#"))
    .map((line) => line.toLowerCase());
};

/** One private token found at a place the caller names (a `path:line`, or `commit message:line`). */
export interface Leak {
  readonly where: string;
  readonly token: string;
}

/** Every token in each `[where, text]` line; case-insensitive substring match (see the header). */
export const findLeaks = (
  lines: Iterable<readonly [where: string, text: string]>,
  tokens: readonly string[],
): Leak[] => {
  if (tokens.length === 0) return [];
  const leaks: Leak[] = [];
  for (const [where, text] of lines) {
    const lower = text.toLowerCase();
    for (const token of tokens) if (lower.includes(token)) leaks.push({ where, token });
  }
  return leaks;
};

/**
 * The refusal text. It must work for an agent with no context: what leaked where, why it is
 * blocking, and the exact repair. Private wording goes into `.private/` or the session, and the
 * tracked text says it generically ("caller A", "a private project"); the tokens themselves are
 * printed because this output stays on the committer's machine.
 */
export const leakReport = (subject: string, leaks: readonly Leak[]): string[] => [
  `${subject}: private names would be published, so nothing was committed:`,
  ...leaks.map(({ where, token }) => `  ${where}: "${token}"`),
  "  This repository and its commit messages are public, and history is never rewritten, so a private",
  "  project name, local path or host detail committed here stays public. Rewrite the text generically",
  '  ("caller A", "a private project", no local paths) and keep the specifics in .private/ (gitignored).',
  `  Tokens come from ${TOKENS_FILE}; a false hit means that token is too broad — narrow it there.`,
];
