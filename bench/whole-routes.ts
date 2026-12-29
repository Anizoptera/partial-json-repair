#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Which whole input should a built-in parser read? Per input class, `parse` as shipped against the
 * scanner alone (`builtinParsers: false`) and against the diagnostics path, which never tries a
 * built-in parser. `docs/DESIGN-REVIEW.md` F14b cites this; re-run it before moving a route.
 *
 * `bun bench/whole-routes.ts` measures Bun, then bundles this file and runs the same code under
 * `node`. Each figure is the fastest of interleaved batches in one process (`estimateEach`), so the claim is the RATIO;
 * machine load moves the absolute times.
 *
 * The classes are the shapes the route choice in `builtinRead` (src/builtin-route.ts) turns on: complete
 * JSON pretty and compact, a reply cut off mid-stream, comments and trailing commas, and damage the
 * gate declines early or only late. Damage late in text ending with a closer is where a speculative
 * route wastes the most: the attempt and the gate both read nearly all of it first, so it is the
 * narrowest margin and the first class to watch when the scanner or the gate changes.
 */
import { spawnSync } from "node:child_process";

import { diagnostics, initParser, parse as configuredParse } from "../src/index";
import { isDeepStrictEqual } from "node:util";
import { scratchDir } from "../scripts/scratch";
import { estimateEach } from "./estimator";

const record = (i: number) => ({
  id: i,
  name: `item number ${i} with a longer label`,
  score: i * 1.25,
  tags: ["alpha", "beta", i % 3 === 0 ? "gamma" : "delta"],
  nested: { ok: i % 2 === 0, note: null, ratio: i / 7 },
});

const classes = (count: number) => {
  const value = { items: Array.from({ length: count }, (_, i) => record(i)) };
  const pretty = JSON.stringify(value, null, 2);
  const cut = pretty.slice(0, Math.floor(pretty.length * 0.73));
  // Both cuts fall in the last nested object. Close only open containers.
  // Borrowing the original ratio would silently add digits beyond the cut.
  const missing = cut.endsWith('"note": ');
  const ratio = cut.lastIndexOf('"ratio": ');
  if (!missing && (ratio < cut.lastIndexOf("{") || !Number.isFinite(Number(cut.slice(ratio + 9)))))
    throw new Error("Unrecognized whole-route cut. Derive its unfinished field from the source.");
  const tail = missing ? cut.slice(0, cut.lastIndexOf(",")) : cut;
  const partial = JSON.parse(tail + "}}]}") as typeof value;
  const token = {
    path: ["items", partial.items.length - 1, "nested", missing ? "note" : "ratio"],
    kind: missing ? "missing" : "number",
  };
  return {
    "clean, pretty": { text: pretty, value },
    "clean, compact": { text: JSON.stringify(value), value },
    "cut off": { text: cut, value: partial, cut: token },
    "trailing commas": { text: pretty.replaceAll("\n    }", () => ",\n    }"), value },
    "comment first": { text: `// reply\n${pretty}`, value },
    "damaged early": { text: `{a:1, ${pretty.slice(1)}`, value: { a: 1, ...value } },
    "damaged late": { text: `${pretty.slice(0, -2)}, b: 2}`, value: { ...value, b: 2 } },
  } as const;
};

const counts = [250, 5000];
export function* wholeRoutes() {
  const options = {
    shipped: initParser({}),
    scanner: initParser({ builtinParsers: false }),
    reported: initParser({ diagnostics }),
  };
  for (const count of counts)
    for (const [name, fixture] of Object.entries(classes(count))) {
      const { text, value } = fixture;
      const expected =
        "cut" in fixture
          ? { ok: true, value, complete: false, cut: fixture.cut }
          : { ok: true, value, complete: true };
      // Agreement between routes cannot expose a shared loss. Only the
      // diagnostic call owes a report in addition to the source result.
      const routes = Object.entries(options).map(([id, settings]) => {
        const run = () => configuredParse(text, settings);
        const check = () => {
          const answer = run();
          const { diagnostics: report, ...facts } = { diagnostics: undefined, ...answer };
          const matched =
            (id === "reported") === (report !== undefined) && isDeepStrictEqual(facts, expected);
          return { answer, matched };
        };
        return { id, settings, run, check };
      });
      yield { count, name, fixture, routes };
    }
}
const measure = (): void => {
  const runtime = typeof Bun === "undefined" ? `node ${process.version}` : `bun ${Bun.version}`;
  console.log(`${runtime}: ratio = other route / shipped parse; above 1 means shipped is faster`);
  for (const {
    name,
    fixture: { text },
    routes,
  } of wholeRoutes()) {
    for (const route of routes)
      if (!route.check().matched)
        throw new Error(
          `${name}: ${route.id} disagrees with the source. Check the value, cut and diagnostics before timing.`,
        );
    // Interleaved, so drift in machine load lands on all three routes alike.
    const best = estimateEach(Object.fromEntries(routes.map(({ id, run }) => [id, run])));
    const shipped = best.shipped;
    if (shipped === undefined) throw new Error("Missing shipped parse reference for " + name);
    const ratios = Object.entries(best)
      .filter(([id]) => id !== "shipped")
      .map(
        ([id, time]) =>
          `  vs ${id === "reported" ? "diagnostics" : id} ${(time / shipped).toFixed(2)}x`,
      );
    console.log(
      `${String(text.length).padStart(8)} ${name.padEnd(16)} shipped ${(shipped / 1e6).toFixed(3).padStart(8)} ms` +
        ratios.join(""),
    );
  }
};

// Under Node this file runs only as its own bundle, so it is the entry. `typeof Bun` is tested FIRST:
// Bun's bundler rewrites `import.meta.main` into `__require.main`, which Node's ES module scope lacks,
// so evaluating it there throws before anything is measured.
const entry = typeof Bun === "undefined" || import.meta.main;
if (entry && process.argv.includes("--jobs")) {
  console.log(
    JSON.stringify(
      Array.from(wholeRoutes()).flatMap(({ count, name, routes }) =>
        routes.map(({ id }) => [count, name, id]),
      ),
    ),
  );
  process.exit(0);
}
if (entry) measure();
if (typeof Bun !== "undefined" && entry && !process.argv.includes("--bun-only")) {
  using scratch = scratchDir("pjr-routes-");
  {
    const built = await Bun.build({
      entrypoints: [import.meta.path],
      target: "node",
      format: "esm",
      outdir: scratch.path,
    });
    const output = built.outputs[0]?.path;
    if (!built.success || output === undefined) throw new Error("whole-routes bundle failed");
    // Every supported Node release, resolved as the speed matrix resolves them; PATH's `node` is
    // whatever the shell picked and may be none of them. Imported here, not at the top: the bundle
    // Node runs contains this file, and `runtimes.ts` reads `.tool-versions` beside the repository
    // when it loads, which the bundle's scratch directory lacks.
    const { supportedNodeRuntimes } = await import("./prior-art/runtimes");
    for (const runtime of supportedNodeRuntimes()) {
      const [command, ...prefix] = runtime.argv;
      if (command === undefined) throw new Error(`${runtime.label}: no executable`);
      const node = spawnSync(command, [...prefix, output], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "inherit"],
      });
      if (node.status !== 0) throw new Error(`${runtime.label} exited ${String(node.status)}`);
      process.stdout.write(node.stdout);
    }
  }
}
