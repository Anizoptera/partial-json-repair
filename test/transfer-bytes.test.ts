// SPDX-License-Identifier: Apache-2.0

import { expect, test } from "vitest";
import { ReadableStream as WebReadableStream } from "node:stream/web";
import { decodeUpdates, encodeUpdateBytes, parseStream } from "../src/index";
import type { AzaJsonTransferFailure } from "../src/index";

test("materialized frame size does not multiply network-body deliveries", async () => {
  // Both calls send one reading. Parser-sized slicing adds no decodable progress and makes
  // native stream bridges process more packets solely because that reading contains more text.
  const counts = await Promise.all(
    [32, 64 * 1024].map(async (length) => {
      const body = encodeUpdateBytes(
        [{ ok: true, value: { text: "x".repeat(length) } }],
        (failure) => {
          throw new Error(failure.kind);
        },
      );
      let count = 0;
      try {
        for await (const packet of body) {
          if (packet.byteLength === 0) throw new Error("empty network-body delivery");
          count++;
        }
        return count;
      } finally {
        await body.return?.();
      }
    }),
  );
  expect(counts[1]).toBe(counts[0]);
});

test("Fetch bodies send recovered values while source failures stay on the server", async () => {
  const cause = new Error("private backend cause");
  let released = false;
  async function* input() {
    try {
      yield '{"text":"available';
      throw cause;
    } finally {
      released = true;
    }
  }
  const failures: AzaJsonTransferFailure[] = [];
  const body = encodeUpdateBytes(
    parseStream(input()),
    (failure) => {
      failures.push(failure);
    },
    null,
  );
  const response = new Response(WebReadableStream.from(body));
  if (response.body === null) throw new Error("missing Fetch body");
  const received = decodeUpdates(response.body);
  const values: unknown[] = [];
  try {
    for await (const result of received) {
      if (!result.ok) throw new Error(result.failure.kind);
      values.push(result.value);
    }
    expect(values).toEqual([{ text: "available" }]);
    expect(failures).toHaveLength(1);
    const failure = failures[0];
    if (failure?.kind !== "source-failed") throw new Error("missing original backend failure");
    expect(failure.cause).toBe(cause);
    expect(released).toBe(true);
  } finally {
    await received.close();
    await body.return?.();
  }
});

test("cancelling a byte body interrupts a pending source read", async () => {
  const { promise, resolve } = Promise.withResolvers<void>();
  const requested = Promise.withResolvers<void>();
  let sourceReleased = false;
  const input = new ReadableStream<string>(
    {
      async pull(stream) {
        requested.resolve();
        await promise;
        if (!sourceReleased) stream.close();
      },
      cancel() {
        sourceReleased = true;
        resolve();
      },
    },
    { highWaterMark: 0 },
  );
  const failures: AzaJsonTransferFailure[] = [];
  const body = encodeUpdateBytes(
    parseStream(input),
    (failure) => {
      failures.push(failure);
    },
    { signal: new AbortController().signal },
  );
  const response = new Response(WebReadableStream.from(body));
  if (response.body === null) throw new Error("missing Fetch body");
  const reader = response.body.getReader();
  await reader.read(); // The header needs no source input.
  const pending = reader.read();
  try {
    await requested.promise;
    await reader.cancel("network disconnected");
    expect((await pending).done).toBe(true);
    expect(sourceReleased).toBe(true);
  } finally {
    resolve();
    reader.releaseLock();
    await body.return?.();
  }
});

test("a failing local failure handler releases the owned encoder", async () => {
  const cause = new Error("local failure handler");
  let released = false;
  async function* source() {
    try {
      yield { ok: true as const, value: Symbol("not transferable") };
    } finally {
      released = true;
    }
  }
  const body = encodeUpdateBytes(source(), () => {
    throw cause;
  });
  await body.next();
  await expect(body.next()).rejects.toBe(cause);
  expect(released).toBe(true);
  expect((await body.next()).done).toBe(true);
});
