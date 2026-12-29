// SPDX-License-Identifier: Apache-2.0
import type { Row } from "../corpus/record";

type Difference = { id: string; surface: string; recorded: string; actual: string };

// A match borrows the recorded answer. Keep an empty difference distinct
// from an absent result because refusal can block a dependent writer.
export function readReplay(route: "binding" | "native", matched: string, lines: string[]) {
  const matches = new Set<string>();
  const changes = new Map<string, Difference>();
  const conflicts = new Set<string>();
  for (const key of matched.split("\n")) {
    if (!key) continue;
    if (matches.has(key)) conflicts.add(key);
    matches.add(key);
  }
  // Source text can contain the delimiters. Only the line prefixes frame a pair.
  for (let i = 0; i + 2 < lines.length; i++) {
    const rec = lines[i + 1] ?? "";
    const act = lines[i + 2] ?? "";
    if (!rec.startsWith("  recorded: ") || !act.startsWith("  actual:   ")) continue;
    const [id, surface] = (lines[i] ?? "").split(" ", 2);
    if (id === undefined || id === "" || surface === undefined || surface === "")
      throw new Error("conform: missing row id or surface");
    const key = id + " " + surface;
    if (matches.has(key) || changes.has(key)) conflicts.add(key);
    changes.set(key, { id, surface, recorded: rec.slice(12), actual: act.slice(12) });
    i += 2;
  }
  const answer = (row: Pick<Row, "id" | "observed">, surface: string) => {
    const key = row.id + " " + surface;
    return matches.has(key) ? row.observed[surface] : changes.get(key)?.actual;
  };
  for (const key of conflicts)
    console.error(
      "conform: repeated Rust",
      route,
      "result for",
      key,
      "— emit one match or difference per call and delivery.",
    );
  return { matches, changes, answer, valid: conflicts.size === 0 };
}

export type Replay = ReturnType<typeof readReplay>;
