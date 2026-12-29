// SPDX-License-Identifier: Apache-2.0
import { isDeepStrictEqual } from "node:util";
import { sourceData } from "./source-delivery";
import type { CorpusOptions } from "../corpus/profile";
import { canonical } from "../corpus/canonical";

type Reading = { value: unknown };
type Answer =
  | ({ ok: true } & Reading)
  | { ok: false; failure: { kind: string; recovered?: Reading } };

// A policy can forbid accepting the input while still promising its recovered
// content. Comparing only the failure kind would miss identical loss on both sides.
export function judgeRecovery(
  answer: string,
  surface: string,
  expected: { value: unknown; refusal?: string | null; exactText?: string | undefined },
  profile: CorpusOptions,
  decode: (text: string) => unknown,
) {
  try {
    const exact = profile.exactNumbers === true;
    const result = decode(answer) as Answer;
    const actual = result.ok ? null : result.failure.kind;
    const decision =
      expected.refusal === undefined
        ? result.ok
          ? "unjudged"
          : "review refusal"
        : actual === expected.refusal
          ? result.ok
            ? "expected success"
            : "expected refusal"
          : "wrong decision";
    const reading = result.ok ? result : result.failure.recovered;
    if (!reading || !Object.hasOwn(reading, "value")) return { decision, content: "missing value" };
    // Only successful repair returns JSON text. A recovered string is already data.
    const writer = result.ok && surface === "repair";
    const value = writer
      ? decode(canonical(sourceData(reading.value as string, { exact, nullPrototype: false })))
      : reading.value;
    // A JSON writer cannot carry object prototypes. A retained value on
    // refusal still owes them, including when repair was the requested verb.
    const text = (exact ? expected.exactText : undefined) ?? JSON.stringify(expected.value);
    const target = decode(
      canonical(
        sourceData(text, { exact, nullPrototype: !writer && profile.nullPrototype === true }),
      ),
    );
    return {
      decision,
      content: isDeepStrictEqual(value, target) ? "value matched" : "value differs",
    };
  } catch {
    // Canonical extensions require a lossless interpretation.
    return { decision: "unjudged", content: "unjudged encoding" };
  }
}
