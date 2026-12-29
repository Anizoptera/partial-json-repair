// SPDX-License-Identifier: Apache-2.0

/**
 * What the transport layer costs over the parser it wraps.
 *
 * Two questions, each with a live rival answer, and each changing something a reader is told:
 *
 * ① Is `parseStream` affordable against a hand-written `feed` loop? It adds an async generator, a
 *    source-shape probe and an abort check per chunk. If that costs little, the README can recommend
 *    it without qualification; if it costs a lot, the honest advice is to drive `feed` directly.
 * ② Is feeding BYTES worse than feeding text? The parser decodes and holds an undecoded tail so a
 *    multi-byte character split across chunks survives. A consumer holding `Uint8Array` could decode
 *    it themselves instead — and would corrupt exactly that character. The number decides whether
 *    "hand us the bytes" is advice or an apology.
 *
 * Never gates.
 */
import { bench, describe, run } from "./harness.ts";

import { initParser } from "../src/parser";
import { parseStream } from "../src/stream";
import { createStreamParser as configuredCreateStreamParser } from "../src/index";

const CHUNKS = 200;

/** Many top-level values, so `feed` returns something on most chunks rather than only at the end. */
const text = Array.from({ length: 400 }, (_, i) =>
  JSON.stringify({ id: i, name: `item-${i}`, tags: [`a${i}`, `b${i}`], ok: i % 2 === 0 }),
).join("\n");

const size = Math.ceil(text.length / CHUNKS);
const chunks = Array.from({ length: CHUNKS }, (_, i) => text.slice(i * size, (i + 1) * size));
const bytes = chunks.map((c) => new TextEncoder().encode(c));

const parser = initParser();

// Both modes drain the same transport, including the tail. Only replay retains
// deliveries so a duplicate cannot replace a missing record at equal count.
type Source = typeof chunks | typeof bytes;
const transports = {
  feed(source: Source, capture?: unknown[]) {
    const sp = configuredCreateStreamParser(parser);
    for (const chunk of source) for (const item of sp.feed(chunk)) capture?.push(item);
    for (const item of sp.end()) capture?.push(item);
  },
  async parseStream(source: Source, capture?: unknown[]) {
    for await (const item of parseStream(source)) capture?.push(item);
  },
};

describe(`${CHUNKS} chunks, ${(text.length / 1024).toFixed(0)} KB, 400 values`, () => {
  for (const [transport, drain] of Object.entries(transports)) {
    for (const source of [chunks, bytes]) {
      const label = transport === "feed" ? "feed loop" : transport;
      const input = source === bytes ? "bytes" : "text";
      const floor = transport === "feed" && source === chunks ? " (floor)" : "";
      bench(
        `${label}, ${input}${floor}`,
        () => drain(source),
        async () => {
          const actual: unknown[] = [];
          await drain(source, actual);
          return {
            input: chunks,
            settings: { transport, encoding: source === bytes ? "utf8" : "text" },
            expected: text.split("\n").map((line) => ({
              ok: true,
              value: JSON.parse(line) as object,
              complete: true,
            })),
            actual,
          };
        },
      );
    }
  }
});

await run();
