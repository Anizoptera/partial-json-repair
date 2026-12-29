// SPDX-License-Identifier: Apache-2.0

import { Readable } from "node:stream";
import { ReadableStream as WebReadableStream } from "node:stream/web";
import { isDeepStrictEqual } from "node:util";
import { listenBytes } from "../bench/prior-art/http-server";
import type { HttpServer } from "../bench/prior-art/http-server";
import { decodeUpdates, encodeUpdateBytes, NETWORK_PREVIEW, parseStream } from "../src/index";
import type { AzaJsonChunkSource, AzaJsonTransferFailure } from "../src/index";

// Use actual stream implementations on both sides of actual sockets. The codec must not need
// framework-specific filtering, chunk coercion or a second pump to preserve its caller contract.
export async function httpTransferProbe(framework: HttpServer): Promise<void> {
  const chunks = [
    '{"label":"Café 🙂","text":"prefix',
    ' grows","items":[1,2]',
    ',"text":"corrected","items":[2,3]}',
  ];
  const sources = {
    array: (): AzaJsonChunkSource => chunks,
    async: async function* () {
      yield* chunks;
    },
    node: (): AzaJsonChunkSource => Readable.from(chunks),
    web: (): AzaJsonChunkSource => WebReadableStream.from(chunks),
  };
  const failures: AzaJsonTransferFailure[] = [];
  const backendCause = new Error("server source failure");
  const waiting = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const cancelled = Promise.withResolvers<void>();
  let cancellationObserved = false;
  let activeBody: AsyncIterableIterator<Uint8Array> | undefined;
  const server = await listenBytes(framework, (url) => {
    const key = new URL(url, "http://transfer.invalid").pathname.slice(1);
    let source: AzaJsonChunkSource;
    if (key === "failure") {
      source = new WebReadableStream<string>(
        {
          start(controller) {
            controller.enqueue('{"text":"recoverable');
          },
          pull(controller) {
            controller.error(backendCause);
          },
        },
        { highWaterMark: 0 },
      );
    } else if (key === "cancel") {
      source = new WebReadableStream<string>(
        {
          start(controller) {
            controller.enqueue('{"text":"available');
          },
          async pull(controller) {
            waiting.resolve();
            await release.promise;
            if (!cancellationObserved) controller.close();
          },
          cancel() {
            cancellationObserved = true;
            cancelled.resolve();
            release.resolve();
          },
        },
        { highWaterMark: 0 },
      );
    } else {
      const make = Object.entries(sources).find(([name]) => name === key)?.[1];
      if (make === undefined) throw new Error(`${framework}: unknown transfer stream`);
      source = make();
    }
    const body = encodeUpdateBytes(parseStream(source, NETWORK_PREVIEW), (failure) => {
      failures.push(failure);
    });
    if (key === "cancel") activeBody = body;
    return body;
  });
  let client: ReturnType<typeof decodeUpdates> | undefined;
  let guard: ReturnType<typeof setTimeout> | undefined;
  try {
    const receipts = await Promise.allSettled(
      Object.keys(sources).map(async (key) => {
        // Network chunking is owned by the host, independently of the producer's chunk boundaries.
        const response = await fetch(`${server.url}/${key}`);
        if (response.body === null) throw new Error(`${framework}: missing ${key} response body`);
        const input = key === "node" ? Readable.from(response.body) : response.body;
        const received = decodeUpdates(input);
        try {
          let last: unknown;
          let count = 0;
          for await (const result of received) {
            if (!result.ok)
              throw new Error(`${framework}: ${key} receipt failed`, { cause: result.failure });
            last = result.value;
            count++;
          }
          if (
            count === 0 ||
            !isDeepStrictEqual(last, { label: "Café 🙂", text: "corrected", items: [2, 3] })
          )
            throw new Error(
              `${framework}: ${key} lost corrected values or changed Unicode content`,
            );
        } finally {
          await received.close();
        }
      }),
    );
    for (const receipt of receipts) if (receipt.status === "rejected") throw receipt.reason;
    const failed = await fetch(`${server.url}/failure`);
    if (failed.body === null) throw new Error(`${framework}: missing recovered failure body`);
    client = decodeUpdates(failed.body);
    const recovered = await client.next();
    if (
      recovered.done === true ||
      !recovered.value.ok ||
      !isDeepStrictEqual(recovered.value.value, { text: "recoverable" }) ||
      (await client.next()).done !== true
    )
      throw new Error(`${framework}: source failure lost recovery or leaked into the wire`);
    await client.close();
    if (
      failures.length !== 1 ||
      failures[0]?.kind !== "source-failed" ||
      failures[0].cause !== backendCause
    )
      throw new Error(`${framework}: source failure did not reach the local handler`);
    failures.length = 0;
    const response = await fetch(`${server.url}/cancel`);
    if (response.body === null) throw new Error(`${framework}: missing cancellation body`);
    client = decodeUpdates(response.body);
    const received = client;
    const disconnect = (async () => {
      const first = await received.next();
      if (
        first.done === true ||
        !first.value.ok ||
        !isDeepStrictEqual(first.value.value, { text: "available" })
      )
        throw new Error(`${framework}: no useful preview arrived before source completion`);
      await waiting.promise;
      await received.close();
    })();
    // This bounds a failed disconnect, never decides readiness. Reserve the final second of the
    // unit-case failure budget for owned stream and server cleanup.
    const runaway = new Promise<never>((_resolve, reject) => {
      guard = setTimeout(() => {
        reject(new Error(`${framework}: disconnect did not release its pending producer`));
      }, 4000);
    });
    try {
      await Promise.race([disconnect, runaway]);
      // A failed cancellation has no event to join during cleanup; keep its assertion guarded.
      await Promise.race([cancelled.promise, runaway]);
    } finally {
      clearTimeout(guard);
      release.resolve();
      waiting.resolve();
      await activeBody?.return?.();
      await disconnect;
    }
    if (failures.length > 0)
      throw new Error(`${framework}: backend failures during HTTP transfer`, { cause: failures });
  } finally {
    clearTimeout(guard);
    release.resolve();
    await client?.close();
    await activeBody?.return?.();
    await server.close();
  }
}
