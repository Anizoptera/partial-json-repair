// SPDX-License-Identifier: Apache-2.0
// test-scope: private-modules

import { isDeepStrictEqual } from "node:util";
import { createServer } from "node:http";
import { once } from "node:events";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { expect, test } from "vitest";
import {
  NETWORK_PREVIEW,
  diagnostics,
  parseStream,
  streamPacing,
  encodeUpdateBytes,
} from "../src/index";
import { encodeUpdates } from "../src/transfer-encode";
import { decodeUpdates } from "../src/transfer-decode";
import { isBytes } from "../src/transport";

test("wire writes preserve non-ASCII content when a sender slice bisects a surrogate pair", async () => {
  const value = "🙂é".repeat(400);
  const encoded = encodeUpdates(parseStream([JSON.stringify(value)]));
  async function* writes() {
    for await (const result of encoded) {
      if (!result.ok) throw new Error(result.failure.kind);
      yield result.value;
    }
  }
  const decoded = decodeUpdates(writes());
  try {
    const first = await decoded.next();
    if (first.done === true || !first.value.ok) throw new Error("missing decoded text");
    expect(first.value.value).toBe(value);
  } finally {
    await decoded.close();
    await encoded.close();
  }
});

test("transfer reconstructs actual parser deliveries across independent byte boundaries", async () => {
  const expected: unknown[] = [];
  const parsed = parseStream(
    ['{"text":"Café 🙂 ' + "growing ".repeat(256) + '","items":[1,2],"exact":1e400}'],
    { ...NETWORK_PREVIEW, pacing: streamPacing({ publicationMilliseconds: 0 }), summary: true },
  );
  async function* observed() {
    for await (const item of parsed) {
      if ("kind" in item && item.kind === "summary") {
        yield item;
        continue;
      }
      const outcome = "kind" in item ? item.outcome : item;
      // Completion-only source readings have no changed value to deliver over the wire.
      if (
        outcome.ok &&
        (expected.length === 0 || !isDeepStrictEqual(expected.at(-1), outcome.value))
      )
        expected.push(outcome.value);
      yield item;
    }
  }
  const body = encodeUpdateBytes(observed(), (failure) => {
    throw new Error(failure.kind);
  });
  let serving: Promise<void> | undefined;
  const server = createServer((_request, response) => {
    serving = pipeline(Readable.from(body), response);
    // pipeline owns socket backpressure and cleanup; its original promise is checked below.
    serving.catch(() => undefined);
  });
  try {
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const address = server.address();
    if (address === null || typeof address === "string") throw new Error("missing HTTP listener");
    const response = await fetch(`http://127.0.0.1:${address.port}`);
    if (response.body === null) throw new Error("missing HTTP body");
    const reader = response.body.getReader();
    const network = async function* () {
      try {
        for (;;) {
          // eslint-disable-next-line no-await-in-loop -- Network reads are sequential; this adapter changes only chunk boundaries.
          const result = await reader.read();
          if (result.done) return;
          const bytes: unknown = result.value;
          if (!isBytes(bytes)) throw new Error("HTTP body did not return bytes");
          // Source chunks do not choose receipt boundaries, including inside multibyte characters.
          for (let index = 0; index < bytes.length; index++) yield bytes.subarray(index, index + 1);
        }
      } finally {
        await reader.cancel();
        reader.releaseLock();
      }
    };
    const decoded = decodeUpdates(network());
    const received: unknown[] = [];
    try {
      for await (const result of decoded) {
        if (!result.ok) throw new Error(result.failure.kind);
        received.push(result.value);
      }
      expect(expected.length).toBeGreaterThan(2);
      expect(received.length).toBe(expected.length);
      for (let index = 0; index < expected.length; index++)
        expect(isDeepStrictEqual(received[index], expected[index])).toBe(true);
    } finally {
      await decoded.close();
      await body.return?.();
      await parsed.close();
    }
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve, reject) => {
      server.close((cause) => {
        if (cause === undefined) resolve();
        else reject(cause);
      });
    });
    await serving;
  }
});

test("truncated and repeated transfer frames fail without losing the prior reading", async () => {
  const text: Uint8Array[] = [];
  const encoded = encodeUpdates(parseStream(['{"text":"received"}']));
  try {
    for await (const result of encoded) {
      if (!result.ok) throw new Error(result.failure.kind);
      text.push(result.value);
    }
  } finally {
    await encoded.close();
  }
  const decoder = new TextDecoder();
  const wire =
    text.map((bytes) => decoder.decode(bytes, { stream: true })).join("") + decoder.decode();
  const lines = wire.split("\n");
  const header = lines[0];
  const update = lines[1];
  if (header === undefined || update === undefined) throw new Error("missing transfer frames");
  await Promise.all(
    [header + "\n" + update + "\n", header + "\n" + update + "\n" + update + "\n"].map(
      async (broken) => {
        const decoded = decodeUpdates([broken]);
        const outcomes = [];
        try {
          for await (const result of decoded) outcomes.push(result);
        } finally {
          await decoded.close();
        }
        expect(outcomes.length).toBe(2);
        const failed = outcomes[1];
        expect(failed?.ok).toBe(false);
        if (failed === undefined || failed.ok) throw new Error("missing transfer failure");
        expect(failed.failure.kind).toBe("invalid-transfer-value");
        expect(isDeepStrictEqual(failed.failure.lastUpdate?.value, { text: "received" })).toBe(
          true,
        );
      },
    ),
  );
});

test("transfer cancellation releases an actual upstream generator and keeps its last update", async () => {
  const controller = new AbortController();
  let released = false;
  let pulls = 0;
  async function* source() {
    try {
      pulls++;
      yield '{"text":"first"}\n';
      pulls++;
      yield '{"text":"second"}\n';
    } finally {
      released = true;
    }
  }
  const parsed = parseStream(source());
  const encoded = encodeUpdates(parsed);
  async function* chunks() {
    for await (const result of encoded) {
      if (!result.ok) throw new Error(result.failure.kind);
      yield result.value;
    }
  }
  const decoded = decodeUpdates(chunks(), { signal: controller.signal });
  try {
    const first = await decoded.next();
    expect(first.done).toBe(false);
    expect(pulls).toBe(1);
    controller.abort("consumer stopped");
    const stopped = await decoded.next();
    if (stopped.done === true || stopped.value.ok) throw new Error("missing stopped transfer");
    expect(stopped.value.failure.kind).toBe("aborted");
    expect(isDeepStrictEqual(stopped.value.failure.lastUpdate?.value, { text: "first" })).toBe(
      true,
    );
    expect(pulls).toBe(1);
  } finally {
    await decoded.close();
    await encoded.close();
    await parsed.close();
  }
  expect(released).toBe(true);
});

test("default transfer keeps backend errors and reports local while sending recovered JSON", async () => {
  const cause = new Error("backend-only failure detail");
  async function* source() {
    yield '{text:"received prefix';
    throw cause;
  }
  const parsed = parseStream(source(), {
    ...NETWORK_PREVIEW,
    diagnostics,
    summary: true,
  });
  const encoded = encodeUpdates(parsed);
  const bytes: Uint8Array[] = [];
  const failures = [];
  try {
    for await (const result of encoded) {
      if (result.ok) bytes.push(result.value);
      else failures.push(result.failure);
    }
    expect(failures.length).toBe(1);
    const failure = failures[0];
    if (failure?.kind !== "source-failed") throw new Error("missing backend source failure");
    expect(failure.cause).toBe(cause);
    const decoder = new TextDecoder();
    const wire =
      bytes.map((part) => decoder.decode(part, { stream: true })).join("") + decoder.decode();
    for (const text of [
      "backend-only failure detail",
      "source-failed",
      "diagnostics",
      "confidence",
      "summary",
      "complete",
    ])
      expect(wire.includes(text)).toBe(false);
    const decoded = decodeUpdates(bytes);
    const values: unknown[] = [];
    try {
      for await (const result of decoded) {
        if (!result.ok) throw new Error(result.failure.kind);
        values.push(result.value);
      }
    } finally {
      await decoded.close();
    }
    expect(values.length).toBeGreaterThan(0);
    for (const value of values)
      expect(isDeepStrictEqual(value, { text: "received prefix" })).toBe(true);
  } finally {
    await encoded.close();
    await parsed.close();
  }
});
