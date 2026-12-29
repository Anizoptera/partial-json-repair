import type { Miniflare, MiniflareOptions } from "miniflare";

/**
 * Sends `path` to the worker at the address miniflare reports ready, never through
 * `mf.dispatchFetch`. Miniflare 5 routes `dispatchFetch` through an undici dispatcher that Bun's
 * `fetch` ignores, so under Bun the request goes to the literal `http://localhost/` (port 80) and
 * fails with ECONNREFUSED, while the same worker answers under Node and at its ready URL under Bun
 * (probed with miniflare 5.20261216.0, Bun 1.4.5, Node 26.15.1). Every runner here runs on Bun.
 */
export const requestWorker = async (
  mf: Miniflare,
  path: string,
  init?: RequestInit,
): Promise<Response> => fetch(new URL(path, await mf.ready), init);

/**
 * Miniflare options for one workerd worker built from in-memory ES modules, the entry first.
 *
 * Modules are listed explicitly rather than collected from the entry: miniflare's automatic
 * collection refuses the package's `import("node:worker_threads")` at construction, though
 * workerd never takes that branch, and listing them avoids enabling Node compatibility.
 * Paths stay relative: workerd resolves them inside its own module root and refuses one outside.
 * Every runner (platform check, async observer, host memory, web throughput) builds its worker
 * here so the miniflare option shape and the compatibility date have one owner.
 */
export const workerdOptions = (
  modules: readonly (readonly [path: string, contents: string])[],
  extra: Omit<MiniflareOptions, "workers"> = {},
): MiniflareOptions => {
  const [entry] = modules;
  if (entry === undefined) throw new RangeError("a workerd worker needs an entry module");
  return {
    ...extra,
    workers: [
      {
        config: {
          name: "pjr",
          compatibilityDate: "2026-07-01",
          manifest: {
            mainModule: entry[0],
            modules: Object.fromEntries(
              modules.map(([path, contents]) => [path, { type: "esm", contents }] as const),
            ),
          },
        },
      },
    ],
  };
};
