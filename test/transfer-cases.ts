// SPDX-License-Identifier: Apache-2.0

import { isExactNumber, parse } from "../src/index";
import { canonical } from "../scripts/corpus/canonical";

export type TransferObservation = readonly (
  | string
  | readonly ["array", number, readonly (readonly [number, number])[]]
  | readonly ["object", boolean, readonly (readonly [string, number])[]]
)[];

// Observe public values, not wire instructions. Identity is relevant only to containers and exact
// number objects; equal primitive occurrences do not become aliases merely by sharing a wire slot.
export const observeTransfer = (root: unknown): TransferObservation => {
  const seen = new Map<object, number>();
  const pending: unknown[] = [];
  const register = (value: unknown): number => {
    if (typeof value === "object" && value !== null) {
      const prior = seen.get(value);
      if (prior !== undefined) return prior;
      seen.set(value, pending.length);
    }
    pending.push(value);
    return pending.length - 1;
  };
  register(root);
  const result: TransferObservation[number][] = [];
  for (let index = 0; index < pending.length; index++) {
    const value = pending[index];
    if (typeof value !== "object" || value === null || isExactNumber(value)) {
      result.push(canonical(value));
      continue;
    }
    const entries: [string, number][] = [];
    for (const key of Object.keys(value)) {
      const descriptor = Object.getOwnPropertyDescriptor(value, key);
      if (descriptor === undefined || !Object.hasOwn(descriptor, "value"))
        throw new Error("observed value has an accessor");
      const child: unknown = descriptor.value;
      entries.push([key, register(child)]);
    }
    if (Array.isArray(value))
      result.push(["array", value.length, entries.map(([key, id]) => [Number(key), id])]);
    else result.push(["object", Object.getPrototypeOf(value) === null, entries]);
  }
  return result;
};

export interface TransferCase {
  readonly name: string;
  readonly readings: readonly string[];
  readonly nullPrototype?: true;
  readonly retainedText?: readonly string[];
}

// Native recovered values are trees; this extra sender domain exercises JavaScript graph values
// against both receivers without pretending the Rust source type can originate cycles or holes.
export const transferGraphReadings = (): readonly unknown[] => {
  interface Branch {
    text: string;
    self?: Branch;
  }
  const branch: Branch = { text: "shared" };
  branch.self = branch;
  const first = { left: branch, right: branch };
  const changed: Branch = { text: "shared and extended" };
  changed.self = changed;
  const second = { left: changed, right: changed };
  const sparse: unknown[] = [];
  sparse.length = 100_000;
  sparse[99_999] = second;
  const split = { left: changed, right: { text: changed.text } };
  const slots: unknown[] = [];
  slots.length = 4;
  slots[1] = undefined;
  slots[3] = split;
  return [first, second, split, sparse, slots, { done: true }];
};

const held = "unchanged payload ".repeat(64);
export const TRANSFER_CASES: readonly TransferCase[] = [
  {
    name: "fresh moved subtrees retain member layout",
    retainedText: ["UNCHANGED_SUBTREE_MEMBER_LAYOUT"],
    readings: [
      { a: { UNCHANGED_SUBTREE_MEMBER_LAYOUT: { text: "held", items: [1, 2] } } },
      { b: { UNCHANGED_SUBTREE_MEMBER_LAYOUT: { text: "held", items: [1, 2] } } },
    ].map((value) => JSON.stringify(value)),
  },
  {
    name: "UTF-16 and unbalanced text corrections",
    readings: [
      "\uD800middle🙂\uDC00",
      "\uD800changed🙃\uDC00",
      "x",
      "b".repeat(128) + "x" + "b".repeat(128),
      "x",
    ].map((text) => JSON.stringify({ text })),
  },
  {
    name: "separated text corrections retain unchanged intervals",
    retainedText: ["UNCHANGED_LEFT_INTERVAL", "UNCHANGED_RIGHT_INTERVAL"],
    readings: [
      "old:UNCHANGED_LEFT_INTERVAL:old:UNCHANGED_RIGHT_INTERVAL:old",
      "new:UNCHANGED_LEFT_INTERVAL:new:UNCHANGED_RIGHT_INTERVAL:new",
      "start:UNCHANGED_LEFT_INTERVAL:middle:UNCHANGED_RIGHT_INTERVAL:end",
    ].map((text) => JSON.stringify({ text })),
  },
  {
    name: "growing text",
    readings: Array.from({ length: 6 }, (_, index) =>
      JSON.stringify({ reply: { text: "Café 🙂\uD800".repeat(index + 1) } }),
    ),
  },
  {
    name: "moved content",
    readings: [
      JSON.stringify({ a: { text: held } }),
      JSON.stringify({ a: [{ text: held }] }),
      JSON.stringify({ a: [{ text: held }, { text: "new" }] }),
    ],
  },
  {
    name: "record order and deletion",
    readings: ['{"a":1,"b":2}', '{"b":2,"c":3,"a":1}', '{"c":3,"a":4}'],
  },
  {
    name: "distinct nested copies",
    readings: [
      JSON.stringify({ a: { nested: { text: held } } }),
      JSON.stringify({ a: { nested: { text: held } }, b: { nested: { text: held } } }),
    ],
  },
  { name: "array corrections", readings: ['{"x":[1,2,3]}', '{"x":[3,2]}', '{"x":[]}'] },
  {
    name: "number fidelity",
    readings: [
      '{"zero":-0,"exact":1e400,"n":NaN,"missing":undefined}',
      '{"exact":1e400,"zero":0,"n":Infinity}',
      '{"n":-Infinity,"fraction":1e-7,"large":1e30}',
    ],
  },
  {
    name: "dangerous and integer keys",
    readings: [
      '{"2":"two","1":"one","__proto__":{"text":"kept"},"constructor":1,"01":false}',
      '{"constructor":2,"__proto__":{"text":"kept"},"1":"one","2":"two","4294967295":3}',
    ],
  },
  {
    name: "falsy and absent",
    readings: [
      '{"null":null,"false":false,"zero":0,"empty":"","undefined":undefined}',
      '{"undefined":undefined,"empty":""}',
      "{}",
    ],
  },
  {
    name: "unchanged readings",
    readings: [
      '{"text":"same"}',
      '{"text":"same"}',
      '{"text":"different"}',
      '{"text":"different"}',
    ],
  },
  {
    name: "root kind changes",
    readings: ["[]", "{}", '"text"', "false", "null", '{"nested":[{}]}'],
  },
  {
    name: "partial recovered readings",
    readings: ['{"text":"prefix', '{"text":"prefix done","n":12', '{"text":"prefix done","n":123}'],
  },
  {
    name: "null prototype",
    readings: [
      '{"__proto__":{"nested":true},"name":"a"}',
      '{"name":"ab","__proto__":{"nested":true}}',
    ],
    nullPrototype: true,
  },
  {
    name: "deep corrections",
    readings: ["a", "ab"].map(
      (value) => '{"branch":'.repeat(128) + JSON.stringify(value) + "}".repeat(128),
    ),
  },
];

export const recoverTransferCase = (test: TransferCase): unknown[] =>
  test.readings.map((text) => {
    const result = parse(text, test.nullPrototype ? { nullPrototype: true } : undefined);
    if (!result.ok) throw new Error(`source recovery failed for ${test.name}`);
    return result.value;
  });
