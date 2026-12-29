// SPDX-License-Identifier: Apache-2.0

import type { Row } from "../corpus/record";
import type { Replay } from "./replay";

// Agreement permits sharing the check, never skipping it. Only parse emitted text:
// recovery accepts damaged input and a typed refusal promises no JSON.
export function checkWriters(
  rows: Iterable<Row>,
  answer: Replay["answer"],
  decode: (text: string) => unknown,
  scope: "require-writes" | "allow-stream-only" = "require-writes",
): boolean {
  const ts = { whole: 0, selected: 0 };
  const rust = { whole: 0, selected: 0 };
  let broken = 0;
  let missing = 0;
  let calls = 0;
  const check = (id: string, text: string | undefined, sides: ("TS" | "Rust")[]): void => {
    const gap = (): void => {
      missing++;
      console.error("conform: MISSING repair observation", id, sides.join("+"));
    };
    // Text written in steps may put a missing separator before or behind a space, which marks the
    // answer as the stepped one. It is an answer all the same.
    const result = text === undefined ? undefined : decode(text.replace(/^#cooperative /u, ""));
    if (result === null || typeof result !== "object" || !("ok" in result)) {
      gap();
      return;
    }
    if (result.ok === false) return;
    if (result.ok !== true || !("value" in result)) {
      gap();
      return;
    }
    const read = (value: unknown, index?: number): void => {
      if (typeof value !== "string") {
        gap();
        return;
      }
      for (const side of sides) {
        const totals = side === "TS" ? ts : rust;
        if (index === undefined) totals.whole++;
        else totals.selected++;
      }
      try {
        JSON.parse(value);
      } catch {
        broken += sides.length;
        for (const side of sides)
          console.error("conform: BROKEN repair", id, side, index ?? "whole");
      }
    };
    if (!Array.isArray(result.value)) {
      read(result.value);
      return;
    }
    result.value.forEach((item: unknown, index) => {
      if (item !== null && typeof item === "object" && "value" in item) read(item.value, index);
      else gap();
    });
  };
  for (const row of rows) {
    const { id, chunks, observed } = row;
    // The recorder calls repair on whole inputs. Counting only returned observations
    // would let a missing result remove its own obligation.
    if (chunks !== undefined) continue;
    const recorded = observed["repair"];
    calls++;
    const actual = answer(row, "repair");
    const same = recorded !== undefined && recorded === actual;
    check(id, recorded, same ? ["TS", "Rust"] : ["TS"]);
    if (!same) check(id, actual, ["Rust"]);
  }
  console.log(
    `conform: writers on ${calls} rows (whole/selected) TS ${ts.whole}/${ts.selected}, Rust ${rust.whole}/${rust.selected}, ${broken} unreadable, ${missing} missing`,
  );
  if (calls === 0 && scope === "require-writes") {
    console.error("conform: no writer rows. Include whole text or byte inputs.");
    return false;
  }
  if (broken + missing === 0) return true;
  console.error(
    "conform: inspect both outputs with bun run rust:conform --only <seed> (before #). Fix missing evidence or emitted JSON before accepting a new recording.",
  );
  return false;
}
