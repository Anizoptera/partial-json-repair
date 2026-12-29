// SPDX-License-Identifier: Apache-2.0

/** Decode nested values without consuming the host call stack. */
import { AzaJsonExactNumber as ExactNumber } from "../../../src/exact-number";
import type { AzaJson as Value } from "../../../src/types";
import type { Reader } from "./engine-wire-reader";

type Cursor = Pick<Reader, "byte" | "double" | "utf8" | "string" | "length" | "path" | "span">;
type Frame =
  | { readonly kind: "array"; readonly value: Value[]; remaining: number }
  | {
      readonly kind: "object";
      readonly value: Record<string, Value>;
      remaining: number;
      key: string;
    }
  | { readonly kind: "match" };

function key(reader: Cursor): string {
  const tag = reader.byte();
  if (tag !== 6 && tag !== 7) throw new RangeError("invalid key tag");
  return reader.string(tag);
}

export function readValue(reader: Cursor, nullPrototype: boolean): Value {
  // The core accepts depths beyond the JS stack. Keep one frame per ancestor, and attach each
  // child once; match metadata follows its child on the wire and must wait for that child too.
  let frames: Frame[] | undefined;
  while (true) {
    const tag = reader.byte();
    let value: Value;
    if (tag === 0) value = null;
    else if (tag === 1) value = false;
    else if (tag === 2) value = true;
    else if (tag === 3) value = undefined;
    else if (tag === 4) value = reader.double();
    else if (tag === 5) value = new ExactNumber(reader.utf8());
    else if (tag === 6 || tag === 7) value = reader.string(tag);
    else if (tag === 8) {
      const values: Value[] = [];
      const count = reader.length();
      if (count > 0) {
        (frames ??= []).push({ kind: "array", value: values, remaining: count });
        continue;
      }
      value = values;
    } else if (tag === 9) {
      const members: Record<string, Value> = {};
      if (nullPrototype) Object.setPrototypeOf(members, null);
      const count = reader.length();
      if (count > 0) {
        (frames ??= []).push({
          kind: "object",
          value: members,
          remaining: count,
          key: key(reader),
        });
        continue;
      }
      value = members;
    } else if (tag === 10) {
      (frames ??= []).push({ kind: "match" });
      continue;
    } else if (tag === 11) value = reader.span();
    else throw new RangeError("invalid value tag");

    while (true) {
      const frame = frames?.at(-1);
      if (frame === undefined) return value;
      if (frame.kind === "match") {
        frames?.pop();
        const path = reader.path();
        const valueIndex = reader.length();
        const span = reader.span();
        const selectors: number[] = [];
        const count = reader.length();
        for (let i = 0; i < count; i++) selectors.push(reader.length());
        value = { value, path, valueIndex, span, selectors };
        continue;
      }
      if (frame.kind === "array") frame.value.push(value);
      else
        Object.defineProperty(frame.value, frame.key, {
          value,
          enumerable: true,
          configurable: true,
          writable: true,
        });
      frame.remaining--;
      if (frame.remaining > 0) {
        if (frame.kind === "object") frame.key = key(reader);
        break;
      }
      frames?.pop();
      value = frame.value;
    }
  }
}
