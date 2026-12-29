#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * The speed comparison in browser and edge hosts: native WebKit, Playwright Chromium,
 * and workerd through miniflare. Prints the same `Emitted` record `compare.ts`
 * prints, so `baseline.ts` registers each host as one more runner (HLD: the comparison covers every
 * runtime the package ships to).
 *
 * Usage: bun bench/prior-art/web.ts webkit|chromium|workerd [--label]   (run `bun run build` first)
 *
 * The page is cross-origin isolated (COOP/COEP): browsers coarsen `performance.now` to about 1 ms
 * without it, and to 5-20 µs with it. `web-entry.ts` widens its batches to whatever step remains.
 *
 * The run label is `<host> <engine version>`, as every other row carries its release (`bun 1.4.5`):
 * the engine installed here is the one measured, and a label without it left the version to a
 * hand-typed doc line that drifted. `--label` prints only that label, so `baseline.ts` can expect
 * it before forking and refuse a run that reports another engine.
 */
import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { join } from "node:path";
import { openBrowser } from "../../scripts/browser";
import type { BrowserView } from "../../scripts/browser";
import { requestWorker, workerdOptions } from "../../scripts/workerd";

const HOSTS = ["webkit", "chromium", "workerd"] as const;
type Host = (typeof HOSTS)[number];
const host = process.argv[2] as Host;
if (!HOSTS.includes(host))
  throw new Error(`usage: bun bench/prior-art/web.ts ${HOSTS.join("|")} [--label]`);

// `Bun.WebView` drives the system WebKit framework and reports no version of its own; the
// framework's bundle version is the engine build (the user agent freezes it at 605.1.15).
const webkitBuild = (): string => {
  const r = spawnSync(
    "plutil",
    [
      "-extract",
      "CFBundleVersion",
      "raw",
      "/System/Library/Frameworks/WebKit.framework/Resources/Info.plist",
    ],
    { encoding: "utf8" },
  );
  if (r.status !== 0)
    throw new Error(`webkit: could not read the WebKit framework version: ${r.stderr}`);
  return r.stdout.trim();
};

// The workerd release miniflare itself resolves, not the root pin, which a nested copy can shadow.
const workerdRelease = (): string => {
  const req = createRequire(createRequire(import.meta.url).resolve("miniflare"));
  return (req("workerd/package.json") as { version: string }).version;
};

/** The engine version for the label. Chromium's comes from the launched browser alone. */
const engineOf = (view?: BrowserView): string => {
  if (host === "webkit") return webkitBuild();
  if (host === "workerd") return workerdRelease();
  if (view?.engineVersion === undefined)
    throw new Error("chromium: the browser reported no version");
  return view.engineVersion;
};

if (process.argv.includes("--label")) {
  // Chromium may come from `BUN_CHROME_PATH`, so only a launch tells which build runs.
  const view = host === "chromium" ? await openBrowser("chrome") : undefined;
  try {
    console.log(`${host} ${engineOf(view)}`);
  } finally {
    await view?.close();
  }
  process.exit(0);
}

// Minified, as an app bundling the package ships it.
const built = await Bun.build({
  entrypoints: [join(import.meta.dir, "web-entry.ts")],
  target: "browser",
  format: "esm",
  minify: true,
});
const [bundle] = built.outputs;
if (!built.success || bundle === undefined)
  throw new Error(`bundle failed: ${built.logs.map((log) => log.message).join("; ")}`);
const code = await bundle.text();

const inBrowser = async (backend: "webkit" | "chrome"): Promise<string> => {
  const headers = {
    "cross-origin-opener-policy": "same-origin",
    "cross-origin-embedder-policy": "require-corp",
  };
  const server = Bun.serve({
    port: 0,
    fetch: (request) =>
      new URL(request.url).pathname === "/entry.js"
        ? new Response(code, { headers: { ...headers, "content-type": "text/javascript" } })
        : new Response("<!doctype html><title>speed</title>", {
            headers: { ...headers, "content-type": "text/html" },
          }),
  });
  let view: BrowserView | undefined;
  try {
    view = await openBrowser(backend);
    await view.navigate(server.url.href);
    if ((await view.evaluate("crossOriginIsolated")) !== true)
      throw new Error(`${host}: the page is not cross-origin isolated, so its clock is coarse`);
    const label = `${host} ${engineOf(view)}`;
    // `evaluate` awaits the promise, so the result arrives when the measurement finishes.
    return (await view.evaluate(
      `import("/entry.js").then((m) => JSON.stringify(m.measure(${JSON.stringify(label)})))`,
    )) as string;
  } finally {
    try {
      await view?.close();
    } finally {
      await server.stop(true);
    }
  }
};

const inWorkerd = async (): Promise<string> => {
  const { Miniflare } = await import("miniflare");
  const mf = new Miniflare(
    workerdOptions([
      [
        "worker.mjs",
        `import { measure } from "./entry.mjs";\nexport default { fetch: () => new Response(JSON.stringify(measure(${JSON.stringify(`workerd ${engineOf()}`)}))) };\n`,
      ],
      ["entry.mjs", code],
    ]),
  );
  try {
    return await (await requestWorker(mf, "/")).text();
  } finally {
    await mf.dispose();
  }
};

console.log(
  host === "workerd" ? await inWorkerd() : await inBrowser(host === "webkit" ? "webkit" : "chrome"),
);
