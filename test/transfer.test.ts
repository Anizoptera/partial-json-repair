// SPDX-License-Identifier: Apache-2.0

import { expect, test } from "vitest";
import {
  decodeUpdates,
  encodeUpdates,
  parseStream,
  NETWORK_PREVIEW,
  diagnostics,
  isExactNumber,
  createStreamParser,
  sharedView,
  parse,
} from "../src/index";
import { TRANSFER_CASES, recoverTransferCase } from "./transfer-cases";

test("transfer revisions retain unchanged wire content", async () => {
  await Promise.all(
    TRANSFER_CASES.filter((scenario) => scenario.retainedText !== undefined).map(
      async (scenario) => {
        if (scenario.retainedText === undefined) throw new Error("missing retained-text fixture");
        const values = recoverTransferCase(scenario);
        const encoded = encodeUpdates(values.map((value) => ({ ok: true as const, value })));
        let wire = "";
        try {
          for await (const packet of encoded) {
            if (!packet.ok) throw new Error(packet.failure.kind);
            wire += new TextDecoder().decode(packet.value);
          }
          for (const retained of scenario.retainedText) expect(wire.split(retained).length).toBe(2);
        } finally {
          await encoded.close();
        }
      },
    ),
  );
});

test("moving retained text does not resend its payload across replacement shapes", async () => {
  const text = "retained payload whose location changes".repeat(32);
  const readings = [
    { previous: text },
    { next: text },
    { items: [text] },
    { items: [{ nested: { text } }] },
  ];
  const encoded = encodeUpdates(readings.map((value) => ({ ok: true as const, value })));
  const decoder = new TextDecoder();
  let occurrences = 0;
  async function* body() {
    for await (const packet of encoded) {
      if (!packet.ok) throw new Error(packet.failure.kind);
      occurrences += decoder.decode(packet.value).split(text).length - 1;
      yield packet.value;
    }
  }
  const received = decodeUpdates(body());
  const actual: unknown[] = [];
  try {
    for await (const reading of received) {
      if (!reading.ok) throw new Error(reading.failure.kind);
      actual.push(reading.value);
    }
    expect(actual).toEqual(readings);
    expect(occurrences).toBe(1);
  } finally {
    await received.close();
    await encoded.close();
  }
});

test("received ordinary values support native cloning without exposing writable readings", async () => {
  const expected = [
    { text: "first", nested: { items: [1, 2] } },
    { text: "second", nested: { items: [1, 2, 3] } },
  ];
  const encoded = encodeUpdates(expected.map((value) => ({ ok: true as const, value })));
  async function* body() {
    for await (const packet of encoded) {
      if (!packet.ok) throw new Error(packet.failure.kind);
      yield packet.value;
    }
  }
  const received = decodeUpdates(body());
  const copies: unknown[] = [];
  try {
    for await (const reading of received) {
      if (!reading.ok) throw new Error(reading.failure.kind);
      copies.push(structuredClone(reading.value));
      if (typeof reading.value !== "object" || reading.value === null)
        throw new Error("missing object");
      expect(Reflect.set(reading.value, "text", "corrupt")).toBe(false);
    }
    expect(copies).toEqual(expected);
  } finally {
    await received.close();
    await encoded.close();
  }
});

test("repeated nested updates send ancestor keys only when their wire path changes", async () => {
  const key = "ancestor_".repeat(64);
  const expected = Array.from({ length: 16 }, (_, index) => ({
    [key]: { text: "x".repeat(index + 1) },
  }));
  const encoded = encodeUpdates(expected.map((value) => ({ ok: true as const, value })));
  const utf8 = new TextDecoder();
  let wire = "";
  async function* body() {
    for await (const packet of encoded) {
      if (!packet.ok) throw new Error(packet.failure.kind);
      wire += utf8.decode(packet.value, { stream: true });
      yield packet.value;
    }
  }
  const decoded = decodeUpdates(body());
  const values: unknown[] = [];
  try {
    for await (const reading of decoded) {
      if (!reading.ok) throw new Error(reading.failure.kind);
      values.push(reading.value);
    }
    expect(values).toEqual(expected);
    // Once in the first value and once to establish the changed field's path, never per update.
    expect(wire.split(key)).toHaveLength(3);
  } finally {
    await decoded.close();
    await encoded.close();
  }
});

test("malformed relative paths fail atomically and retain the last received value", async () => {
  const encoded = encodeUpdates([{ ok: true, value: { text: "kept" } }]);
  let wire = "";
  try {
    for await (const packet of encoded) {
      if (!packet.ok) throw new Error(packet.failure.kind);
      wire += new TextDecoder().decode(packet.value);
    }
  } finally {
    await encoded.close();
  }
  const prefix = wire.split("\n").slice(0, 2).join("\n") + "\n";
  const broken = [
    [],
    {},
    [1, [-1], 4, "!"],
    [1, [99], 4, "!"],
    [1, [0, 7], 4, "!"],
    [5, [0, "text"], [99]],
    [9, [0]],
    [2, [0], "extra"],
  ];
  await Promise.all(
    broken.map(async (operation) => {
      const received = decodeUpdates([
        prefix,
        JSON.stringify([1, [[1, [0, "text"], 4, "!"], operation]]) + "\n",
      ]);
      const outcomes = [];
      try {
        for await (const outcome of received) outcomes.push(outcome);
      } finally {
        await received.close();
      }
      expect(outcomes).toHaveLength(2);
      const failed = outcomes[1];
      if (failed === undefined || failed.ok) throw new Error("missing receipt failure");
      expect(failed.failure.kind).toBe("invalid-transfer-value");
      expect(failed.failure.lastUpdate?.value).toEqual({ text: "kept" });
    }),
  );
});

test("public transfer delivers repaired JSON while backend errors and metadata stay local", async () => {
  const cause = new Error("backend private detail");
  async function* input() {
    yield '{text:"prefix",n:1e400,';
    throw cause;
  }
  const parsed = parseStream(input(), { ...NETWORK_PREVIEW, diagnostics, summary: true });
  const encoded = encodeUpdates(parsed);
  let sourceFailures = 0;
  async function* network() {
    for await (const result of encoded) {
      if (result.ok) yield result.value;
      else {
        if (result.failure.kind !== "source-failed" || result.failure.cause !== cause)
          throw new Error("backend source cause was changed");
        sourceFailures++;
        expect(result.diagnostics?.counts.repairs).toBeGreaterThan(0);
      }
    }
  }
  const received = decodeUpdates(network());
  let updates = 0;
  try {
    for await (const result of received) {
      if (!result.ok) throw new Error(result.failure.kind);
      const value = result.value;
      if (typeof value !== "object" || value === null) throw new Error("missing repaired object");
      expect(Reflect.ownKeys(value)).toEqual(["text", "n"]);
      expect(Reflect.get(value, "text")).toBe("prefix");
      const number: unknown = Reflect.get(value, "n");
      expect(isExactNumber(number)).toBe(true);
      if (!isExactNumber(number)) throw new Error("lost exact-number value");
      expect(number.text).toBe("1e400");
      expect(Reflect.set(value, "text", "corrupt")).toBe(false);
      updates++;
    }
    expect(updates).toBeGreaterThan(0);
    expect(sourceFailures).toBe(1);
  } finally {
    await received.close();
    await encoded.close();
    await parsed.close();
  }
});

test("completion-only parser changes do not deliver duplicate transferred values", async () => {
  const encoded = encodeUpdates(
    (function* () {
      const parser = createStreamParser({ view: sharedView });
      try {
        for (const chunk of ['{"text":"received', '"} ']) {
          for (const result of parser.feed(chunk))
            if (!result.ok) throw new Error(result.failure.kind);
          const snapshot = parser.snapshot();
          if (!snapshot.ok || snapshot.value === undefined) throw new Error("missing reading");
          yield { ok: true as const, value: snapshot.value.value };
        }
      } finally {
        parser.close();
      }
    })(),
  );
  async function* body() {
    for await (const result of encoded) {
      if (!result.ok) throw new Error(result.failure.kind);
      yield result.value;
    }
  }
  const decoded = decodeUpdates(body());
  const values: unknown[] = [];
  try {
    for await (const result of decoded) {
      if (!result.ok) throw new Error(result.failure.kind);
      values.push(result.value);
    }
    expect(values).toEqual([{ text: "received" }]);
  } finally {
    await decoded.close();
    await encoded.close();
  }
});

test("changed record order survives transfer before later value corrections", async () => {
  await Promise.all(
    [
      [
        '{"head":"kept"}',
        '{"head":"kept","first":{"count":1},"second":true}',
        '{"head":"kept","first":{"count":2},"second":false}',
      ],
      [
        '{"alpha":{"text":"kept"},"beta":[1,2]}',
        '{"beta":[1,2],"alpha":{"text":"kept"}}',
        '{"beta":[1,3],"alpha":{"text":"extended"}}',
      ],
      [
        '{"1":1,"alpha":"kept","beta":[1,2]}',
        '{"2":2,"beta":[1,2],"new":false,"alpha":"kept","1":1}',
      ],
      [
        '{"4294967295":"named","01":"leading","__proto__":{"text":"kept"},"constructor":0}',
        '{"constructor":0,"4294967294":true,"__proto__":{"text":"kept"},"01":"leading","4294967295":"named"}',
      ],
      [
        '{"head":{"text":"kept"},"gone":false,"tail":[]}',
        '{"middle":{"text":"new"},"head":{"text":"kept"},"tail":[]}',
      ],
    ].map(async (texts) => {
      const source = texts.map((text) => {
        const result = parse(text);
        if (!result.ok) throw new Error(result.failure.kind);
        return { ok: true as const, value: result.value };
      });
      const encoded = encodeUpdates(source);
      const utf8 = new TextDecoder();
      let wire = "";
      async function* body() {
        for await (const result of encoded) {
          if (!result.ok) throw new Error(result.failure.kind);
          wire += utf8.decode(result.value, { stream: true });
          yield result.value;
        }
      }
      const decoded = decodeUpdates(body());
      let at = 0;
      const held: object[] = [];
      try {
        for await (const result of decoded) {
          if (!result.ok || typeof result.value !== "object" || result.value === null)
            throw new Error("missing object");
          const expected = source[at];
          if (
            expected === undefined ||
            typeof expected.value !== "object" ||
            expected.value === null
          )
            throw new Error("missing expected object");
          expect(Object.keys(result.value)).toEqual(Object.keys(expected.value));
          expect(result.value).toEqual(expected.value);
          held.push(result.value);
          at++;
        }
        expect(at).toBe(source.length);
        expect(wire.split('"kept"')).toHaveLength(2);
        for (const [index, value] of held.entries()) {
          const expected = source[index];
          if (
            expected === undefined ||
            typeof expected.value !== "object" ||
            expected.value === null
          )
            throw new Error("missing retained expectation");
          expect(Object.keys(value)).toEqual(Object.keys(expected.value));
          expect(value).toEqual(expected.value);
        }
      } finally {
        await decoded.close();
        await encoded.close();
      }
    }),
  );
});

test("transfer accepts omitted and null settings and rejects invalid settings before reading", async () => {
  let pulls = 0;
  function* source() {
    pulls++;
    yield '{"n":1}';
  }
  const parsed = parseStream(source());
  const wrong: unknown = { metadata: true };
  try {
    expect(() => {
      Reflect.apply(encodeUpdates, undefined, [parsed, wrong]);
    }).toThrow(TypeError);
    expect(() => {
      Reflect.apply(decodeUpdates, undefined, [[], wrong]);
    }).toThrow(TypeError);
    expect(pulls).toBe(0);
    const streams = [encodeUpdates(parsed, null), decodeUpdates([], { signal: null })];
    await Promise.all(
      streams.map(async (stream) => {
        expect((await stream.close(null)).ok).toBe(true);
      }),
    );
    expect(pulls).toBe(0);
  } finally {
    await parsed.close();
  }
});

test("skipping an unchanged reading still reuses its newly owned branch after a move", async () => {
  const text = "retained source content ".repeat(128);
  const first = { child: { text } };
  const identical = { child: { text } };
  const moved = { moved: identical.child };
  const encoded = encodeUpdates(
    [first, identical, moved].map((value) => ({ ok: true as const, value })),
  );
  const utf8 = new TextDecoder();
  let wire = "";
  async function* body() {
    for await (const result of encoded) {
      if (!result.ok) throw new Error(result.failure.kind);
      wire += utf8.decode(result.value, { stream: true });
      yield result.value;
    }
  }
  const decoded = decodeUpdates(body());
  const values: unknown[] = [];
  try {
    for await (const result of decoded) {
      if (!result.ok) throw new Error(result.failure.kind);
      values.push(result.value);
    }
    expect(values).toEqual([first, moved]);
    expect(wire.split(text)).toHaveLength(2);
  } finally {
    await decoded.close();
    await encoded.close();
  }
});
