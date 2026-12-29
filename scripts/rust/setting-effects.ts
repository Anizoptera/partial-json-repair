// SPDX-License-Identifier: Apache-2.0
import { isDeepStrictEqual } from "node:util";
import type { AzaJsonSwitchableRepair } from "../../src/types";
import type { Row } from "../corpus/record";
import type { ContractHeader } from "../corpus/selectors";
import { checks, content } from "./effect-cases";
import { canonical } from "../corpus/canonical";
import { sourceData } from "./source-delivery";
import type { Replay } from "./replay";

type Read = (surface: string) => string | undefined;
type Profile = ContractHeader["profiles"][number];
type Emit = (kind: string, entry: object) => void;
function fieldOf(setting: string, profile?: Profile) {
  return setting.startsWith("recover.")
    ? profile?.recover?.[setting.slice(8) as AzaJsonSwitchableRepair]
    : profile?.[setting as keyof Profile];
}
export function settingEffects(
  profiles: readonly Profile[],
  isolated: (a: number, b: number) => string | undefined,
  rust: Replay["answer"],
  native: Replay["answer"],
  decode: (text: string) => unknown,
  emit: Emit,
) {
  // Keep only named inputs. Driving the join from recorded answers would silently
  // erase a comparison if either recorder stopped producing the row.
  const needed = new Set(checks.flatMap((c) => [c.control, c.id]));
  const rows = new Map<string, Row>();
  function collect(row: Row) {
    if (needed.has(row.id)) rows.set(row.id, row);
  }
  const readers = {
    TypeScript: (row: Row, surface: string) => row.observed[surface],
    Rust: rust,
    "Rust native recovery": native,
  };
  const named = new Set(checks.map((check) => check.setting));
  const cases = [...checks];
  // An isolated decision reversal supplies both expected arms without
  // duplicating source fixtures. Also require the retained value on refusal.
  type Decision = [string, unknown];
  function decision(setting: string, left: Row, right: Row, expected: [Decision, Decision]) {
    if (named.has(setting) || left.text === undefined) return;
    rows.set(left.id, left);
    rows.set(right.id, right);
    // Both sides use wire tags. JSON.parse alone would round large
    // integers and turn underflow into zero before the comparison.
    const tagged = (value: unknown) => decode(canonical(value));
    // Only successful repair substitutes null for JavaScript literals.
    // Wire tags distinguish these from strings such as "#nan" and preserve -0.
    const target = ([status, value]: Decision, surface: string) => {
      const result = tagged([status, value]);
      if (surface !== "repair" || status !== "ok") return result;
      return JSON.parse(JSON.stringify(result), (_, item: unknown) =>
        item === "#nan" || item === "#inf" || item === "#-inf" || item === "#undef" ? null : item,
      ) as unknown;
    };
    for (const surface of ["parse", "repair"])
      cases.push({
        setting,
        control: left.id,
        id: right.id,
        source: left.text,
        expected: [target(expected[0], surface), target(expected[1], surface)],
        surfaces: [surface],
        side: undefined,
        inspect: (answer) => {
          const result = answer as Parameters<typeof content>[0];
          if (surface === "repair" && result.ok && typeof result.value === "string")
            return ["ok", tagged(sourceData(result.value, { exact: false, nullPrototype: false }))];
          return content(result, surface);
        },
        change: fieldOf(setting, profiles[right.p]),
      });
  }
  function finish() {
    const effects = new Map<string, Record<string, number>>();
    for (const check of cases) {
      const { setting, control, id, source, change, surfaces, inspect, expected } = check;
      const left = rows.get(control),
        right = rows.get(id);
      const profile = right && profiles[right.p];
      const sameInput = (row: Row) =>
        isDeepStrictEqual(row.chunks ?? row.text ?? row.bytes, source);
      if (
        !left ||
        !right ||
        !sameInput(left) ||
        !sameInput(right) ||
        !isDeepStrictEqual(left.schema, right.schema) ||
        isolated(left.p, right.p) !== setting ||
        !isDeepStrictEqual(fieldOf(setting, profile), change)
      ) {
        emit("missing effect pair", {
          setting,
          control,
          id,
          source,
          change,
          expected,
          surfaces,
          side: check.side,
        });
        continue;
      }
      for (const surface of surfaces) {
        const job = { control, id, surface, expected };
        for (const [side, answer] of Object.entries(readers)) {
          // Both Rust routes use the byte-preserving decoder.
          if (check.side !== undefined && (check.side === "TypeScript") !== (side === "TypeScript"))
            continue;
          const missing: string[] = [];
          const actual = [left, right].map((row) => {
            const read: Read = (s) => answer(row, s);
            if (
              surface === "views" &&
              setting === "view" &&
              row === left &&
              read(surface) === undefined
            )
              return null;
            const raw = surface === "delivery" ? [read("fed"), read("ended")] : [read(surface)];
            if (raw.some((x) => x === undefined || x === "")) {
              missing.push(row.id);
              return { missing: row.id };
            }
            try {
              const answers = raw.map((x) => decode(x ?? ""));
              if (surface === "delivery" || surface === "views") {
                if (!answers.every((x) => Array.isArray(x))) return "invalid delivery";
                return inspect(surface === "delivery" ? answers.flat(2) : answers[0], surface);
              }
              return inspect(answers[0], surface);
            } catch {
              return "invalid answer";
            }
          });
          const verdict =
            missing.length > 0
              ? "missing effect answer"
              : isDeepStrictEqual(expected, actual)
                ? "effect matched"
                : "effect differs";
          emit(verdict, { setting, ...job, side, actual });
          const counts = effects.get(setting) ?? {};
          counts[verdict] = (counts[verdict] ?? 0) + 1;
          effects.set(setting, counts);
        }
      }
    }
    return effects;
  }
  return { collect, decision, finish };
}
