// SPDX-License-Identifier: Apache-2.0

// Whole-input execution and source streaming need separate engine entrypoints; preview-only
// qualification must not silently substitute TypeScript for an unsupported whole-input engine.
import { expect, test } from "vitest";
import {
  auto,
  cooperative,
  findJsonSpanAsync,
  initAsyncParser,
  parseAsync,
  parseManyAsync,
  repairAsync,
} from "../src/async";
import {
  diagnostics,
  findJsonSpan,
  parse,
  parseMany,
  parseStream,
  repair,
  select,
  STREAMING_PREVIEW,
} from "../src/index";

test.each([auto, cooperative])(
  "same-thread whole-input strategies preserve all verb outcomes ($kind)",
  async (execution) => {
    const text = '{"a":"first","a":"hé\\nnext",} {"later":"cut';
    const settings = { diagnostics, select: select([["a"], ["later"]], { occurrences: true }) };
    const parser = initAsyncParser({ ...settings, execution });
    try {
      await Promise.all(
        [text, new TextEncoder().encode(text)].map(async (input) => {
          const [parsed, repaired, span, many] = await Promise.all([
            parseAsync(input, parser),
            repairAsync(input, parser),
            findJsonSpanAsync(input, parser),
            Array.fromAsync(parseManyAsync(input, parser)),
          ]);
          expect(parsed).toEqual(parse(input, settings));
          expect(repaired).toEqual(repair(input, settings));
          expect(span).toEqual(findJsonSpan(input, settings));
          expect(many).toEqual([...parseMany(input, settings)]);
        }),
      );
    } finally {
      parser.close();
    }
  },
);

test("streams and whole-input calls share cooperation without losing cancellation recovery", async () => {
  const controller = new AbortController();
  const input = '{"ready":1,"body":"' + "x".repeat(8 * 1024 * 1024) + '"}';
  let released = 0;
  let reads = 0;
  async function* source() {
    try {
      reads++;
      yield input;
      reads++;
      yield '{"unread":true}';
    } finally {
      released++;
    }
  }
  const streams = Array.from({ length: 2 }, () =>
    parseStream(source(), { ...STREAMING_PREVIEW, signal: controller.signal }),
  );
  try {
    const first = await Promise.all(streams.map((stream) => stream.next()));
    for (const event of first)
      expect(event).toMatchObject({ done: false, value: { kind: "preview" } });
    const whole = parseAsync(input, { execution: cooperative, signal: controller.signal });
    const stop = new Promise<void>((resolve) => {
      setImmediate(() => {
        controller.abort("host cancellation");
        resolve();
      });
    });
    const [result, ...finalItems] = await Promise.all([
      whole,
      ...streams.map(async (stream) => {
        let finalItem;
        for await (const item of stream) finalItem = item;
        return finalItem;
      }),
    ]);
    await stop;
    // Admission may stop the whole-input call before its first slice; invent no recovery for it.
    expect(result).toMatchObject({
      ok: false,
      failure: { kind: "aborted", reason: "host cancellation" },
    });
    if (!result.ok && result.failure.recovered !== undefined)
      expect(result.failure.recovered).toMatchObject({ value: { ready: 1 }, complete: false });
    // These streams did publish a prefix, so their stopped outcomes must retain that data.
    for (const outcome of finalItems)
      expect(outcome).toMatchObject({
        ok: false,
        failure: {
          kind: "aborted",
          reason: "host cancellation",
          recovered: { value: { ready: 1 }, complete: false },
        },
      });
    expect(reads).toBe(2);
    expect(released).toBe(2);
  } finally {
    controller.abort("cleanup");
    await Promise.all(streams.map((stream) => stream.close()));
  }
});
