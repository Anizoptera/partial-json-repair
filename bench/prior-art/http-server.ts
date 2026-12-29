// SPDX-License-Identifier: Apache-2.0

import { once } from "node:events";
import { createServer } from "node:http";
import type { Server } from "node:http";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { ReadableStream } from "node:stream/web";

export const HTTP_SERVERS = ["native", "elysia", "hono", "fastify"] as const;
export type HttpServer = (typeof HTTP_SERVERS)[number];
type Handler = (request: Request) => Response | Promise<Response>;
type Listener = { readonly url: string; close(): Promise<void> };

// Outgoing byte bodies use the server's own stream interface, independently of the Fetch bridge
// needed for raw incoming request bodies. Every pipeline is joined and forgotten after release.
export async function listenBytes(
  framework: HttpServer,
  body: (url: string) => AsyncIterableIterator<Uint8Array>,
): Promise<Listener> {
  if (framework === "fastify") {
    const { default: Fastify } = await import("fastify");
    // A failed probe can leave an active response; shutdown must release its owned socket too.
    const app = Fastify({ logger: false, forceCloseConnections: true });
    app.get("/*", (request, reply) =>
      reply.type("application/octet-stream").send(Readable.from(body(request.url))),
    );
    const url = await app.listen({ port: 0, host: "127.0.0.1" });
    return { url, close: () => app.close() };
  }
  if (framework !== "native" || typeof Bun !== "undefined")
    return listen(
      framework,
      (request) =>
        new Response(ReadableStream.from(body(request.url)), {
          headers: { "content-type": "application/octet-stream" },
        }),
    );
  const active = new Set<Promise<void>>();
  const server = createServer((request, response) => {
    response.setHeader("content-type", "application/octet-stream");
    const writing = pipeline(Readable.from(body(request.url ?? "/")), response)
      .catch(() => undefined) // A peer disconnect is checked by the consumer and producer-release oracle.
      .finally(() => {
        active.delete(writing);
      });
    active.add(writing);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (address === null || typeof address === "string")
    throw new Error("Native HTTP did not bind TCP");
  return {
    url: `http://127.0.0.1:${address.port}`,
    async close() {
      const closed = new Promise<void>((resolve, reject) => {
        server.close((cause) => {
          if (cause === undefined) resolve();
          else reject(cause);
        });
      });
      server.closeAllConnections();
      await Promise.all([closed, ...active]);
    },
  };
}
type DenoHttp = {
  serve(
    options: { hostname: string; port: number; onListen(info: { port: number }): void },
    handler: Handler,
  ): { shutdown(): Promise<void> };
};

// Keep the application identical across frameworks; all requests cross real loopback sockets.
export async function listen(framework: HttpServer, handler: Handler): Promise<Listener> {
  if (framework === "elysia") {
    const { Elysia } = await import("elysia");
    const app =
      typeof Bun === "undefined"
        ? new Elysia({ adapter: (await import("@elysiajs/node")).node() })
        : new Elysia();
    return new Promise((resolve, reject) => {
      app
        .all("/*", ({ request }) => handler(request), { parse: "none" })
        .listen({ port: 0, hostname: "127.0.0.1" }, (info) => {
          // The Node adapter snapshots port zero before binding and omits its native handle from types.
          const native = (info as typeof info & { node?: { server: Server } }).node?.server;
          const ready = async () => {
            if (native !== undefined && !native.listening) await once(native, "listening");
            const address = native?.address();
            const port = typeof address === "object" && address !== null ? address.port : info.port;
            resolve({
              url: `http://127.0.0.1:${port}`,
              close: async () => {
                await info.stop();
              },
            });
          };
          void ready().catch(reject);
        });
    });
  }
  if (framework === "native" || framework === "hono") {
    let fetch = handler;
    if (framework === "hono") {
      const { Hono } = await import("hono");
      const app = new Hono().all("*", (context) => handler(context.req.raw));
      fetch = app.fetch;
    }
    const deno = (globalThis as { Deno?: DenoHttp }).Deno;
    if (deno !== undefined)
      return new Promise((resolve) => {
        const server = deno.serve(
          {
            hostname: "127.0.0.1",
            port: 0,
            onListen: ({ port }) => {
              resolve({ url: `http://127.0.0.1:${port}`, close: () => server.shutdown() });
            },
          },
          fetch,
        );
      });
    if (typeof Bun !== "undefined") {
      const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch });
      return {
        url: server.url.origin,
        close: async () => {
          await server.stop();
        },
      };
    }
    const { serve } = await import("@hono/node-server");
    const server = serve({ fetch, port: 0, hostname: "127.0.0.1", overrideGlobalObjects: false });
    await once(server, "listening");
    const address = server.address();
    if (address === null || typeof address === "string") throw new Error("Hono did not bind TCP");
    return {
      url: `http://127.0.0.1:${address.port}`,
      close: () =>
        new Promise<void>((resolve, reject) => {
          server.close((error) => {
            if (error) reject(error);
            else resolve();
          });
        }),
    };
  }
  const { default: Fastify } = await import("fastify");
  const { getRequestListener } = await import("@hono/node-server");
  // Hijacked responses still own sockets that shutdown must close after an interrupted probe.
  const app = Fastify({ logger: false, forceCloseConnections: true });
  // Use the maintained Fetch bridge for cancellation and response backpressure, not a second shim.
  // Global replacement breaks Bun-native responses and other Node adapters' captured primitives.
  // Keep each server local so starting one cannot change another's Request/Response classes.
  const dispatch = getRequestListener(handler, {
    overrideGlobalObjects: false,
  });
  // Damaged JSON must reach recovery before Fastify's content-type parser can reject or consume it.
  app.addHook("onRequest", async (request, reply) => {
    reply.hijack();
    await dispatch(request.raw, reply.raw);
  });
  app.all("/*", () => undefined);
  const url = await app.listen({ port: 0, host: "127.0.0.1" });
  return { url, close: () => app.close() };
}
