// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { copyFile, mkdir, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { EngineLadder } from "../../rust/js-adapters/src/engine-ladder";
import { NativeEngine } from "../../rust/js-adapters/src/native-engine";
import type { NativeFactories } from "../../rust/js-adapters/src/native-engine";
import { resolveOptions } from "../../src/options";
import { installedNativePackages } from "../../rust/js-adapters/src/native-route";
import { LANE_DEADLINE_MS } from "../run-script";
import { scratchDir } from "../scratch";

type NativeExports = {
  parse: NativeFactories["parse"];
  NativeParser: new (configuration: Uint8Array) => ReturnType<NativeFactories["createParser"]>;
  NativeStream: new () => ReturnType<NativeFactories["createStream"]>;
};

export async function qualifyEngineLadder(
  artifact: string,
  replay?: (engine: EngineLadder<string>) => Promise<void>,
): Promise<void> {
  // Corrupt real native replies so retry tests also exercise decoding and resource ownership.
  const binding = createRequire(import.meta.url)(artifact) as NativeExports;
  let damage = false;
  let calls = 0;
  let releases = 0;
  let replacements = 0;
  const corrupt = (response: Uint8Array) => {
    calls++;
    return damage ? response.subarray(0, 1) : response;
  };
  const primary = {
    name: "primary",
    load: () =>
      NativeEngine.fromFactories({
        parse: (request) => corrupt(binding.parse(request)),
        createParser: (configuration) => {
          const parser = new binding.NativeParser(configuration);
          return {
            execute: (request) => corrupt(parser.execute(request)),
            createStream: (mode) => {
              const stream = parser.createStream(mode);
              return {
                feed: (request) => corrupt(stream.feed(request)),
                end: () => corrupt(stream.end()),
                read: (operation) => corrupt(stream.read(operation)),
                summary: () => corrupt(stream.summary()),
                close: () => {
                  stream.close();
                },
              };
            },
            close: () => parser.close?.(),
          };
        },
        createStream: () => new binding.NativeStream(),
        release: () => {
          releases++;
        },
      }),
  } as const;
  const replacement = {
    name: "replacement",
    load: () => {
      replacements++;
      return NativeEngine.load(artifact);
    },
  } as const;
  const root = new EngineLadder([primary, replacement]);
  const configured = root.configureResolved(resolveOptions());
  assert.ok(configured.ok);
  const ladder = configured.value;
  try {
    const expected = await ladder.parse('{"a":1}');
    assert.ok(expected.ok);
    assert.equal(replacements, 0, "unused fallback must not load");
    damage = true;
    assert.deepEqual(await ladder.parse('{"a":1}'), expected);
    assert.equal(ladder.status.demotions.length, 1, "one carrier fault must have one status entry");
    const before = calls;
    assert.deepEqual(await ladder.parse('{"a":1}'), expected);
    assert.equal(calls, before, "a demoted carrier must not execute again");
    assert.equal(replacements, 1);
    assert.equal(releases, 1, "demotion must release the configured native lease");

    // A new configuration shares process demotion, rather than silently trying the broken rung.
    const sibling = root.configureResolved(resolveOptions());
    assert.ok(sibling.ok);
    try {
      assert.deepEqual(await sibling.value.parse('{"a":1}'), expected);
    } finally {
      assert.ok(await sibling.value.close());
    }
    assert.equal(calls, before);

    for (const verb of ["repair", "findJsonSpan", "parseMany"] as const) {
      damage = false;
      const carrier = { ...primary, load: () => primary.load() };
      const parser = new EngineLadder([carrier, replacement], undefined, resolveOptions());
      try {
        // eslint-disable-next-line no-await-in-loop -- Each fault owns one native configuration and its cleanup.
        const control = await parser[verb]('{"a":1}');
        damage = true;
        // eslint-disable-next-line no-await-in-loop -- Damage follows the successful control on the same native state.
        assert.deepEqual(await parser[verb]('{"a":1}'), control);
      } finally {
        // eslint-disable-next-line no-await-in-loop -- Close the current fault cohort before changing its shared injector.
        assert.ok(await parser.close());
      }
    }
    if (replay !== undefined) await replay(root);

    damage = false;
    const forced = new EngineLadder([primary, replacement], "primary");
    try {
      assert.deepEqual(await forced.parse('{"a":1}'), expected);
      const fallbackCount = replacements;
      damage = true;
      const failure = await forced.parse('{"a":1}');
      assert.ok(!failure.ok && failure.failure.kind === "engine-protocol-failed");
      assert.equal(replacements, fallbackCount, "forced carriers must expose faults");
    } finally {
      assert.ok(await forced.close());
    }

    // A stream's consumed prefix cannot be replayed into a different parser after a fault.
    damage = false;
    const streamPrimary = { ...primary, load: () => primary.load() };
    const streamRoot = new EngineLadder([streamPrimary, replacement], undefined, resolveOptions());
    try {
      const created = await streamRoot.createStream();
      assert.ok(created.ok);
      try {
        assert.equal(created.value.feed('{"a":').length, 0);
        const fallbackCount = replacements;
        damage = true;
        const items = created.value.feed("1}");
        assert.ok(
          items.some(
            (item) => "ok" in item && !item.ok && item.failure.kind === "engine-protocol-failed",
          ),
        );
        assert.equal(replacements, fallbackCount, "stream failure must not switch engines");
      } finally {
        created.value.close();
      }
    } finally {
      assert.ok(await streamRoot.close());
    }

    const missing = { name: "missing", load: () => NativeEngine.load(`${artifact}.absent`) };
    const loadFallback = new EngineLadder([missing, replacement]);
    try {
      assert.deepEqual(await loadFallback.parse('{"a":1}'), expected);
      assert.equal(loadFallback.status.demotions.length, 1);
      assert.equal(loadFallback.status.carrier, "replacement");
    } finally {
      assert.ok(await loadFallback.close());
    }

    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    let pending: NativeEngine | undefined;
    const closingRoot = new EngineLadder([
      {
        name: "pending",
        load: async () => {
          const loaded = NativeEngine.load(artifact);
          if (loaded.ok) pending = loaded.value;
          entered.resolve();
          await release.promise;
          return loaded;
        },
      },
    ]);
    const operation = closingRoot.parse('{"a":1}');
    try {
      await entered.promise;
      const closing = closingRoot.close();
      release.resolve();
      assert.ok(
        !(await operation).ok,
        "closing must prevent a pending operation from consuming input",
      );
      assert.ok(await closing);
      assert.ok(
        pending !== undefined && !pending.parse('{"a":1}').ok,
        "the delayed native engine must be released",
      );
    } finally {
      release.resolve();
      await Promise.allSettled([operation, closingRoot.close()]);
    }
  } finally {
    assert.ok(await ladder.close());
    assert.ok(await root.close());
  }
  console.log(
    "engine ladder: real native replay, process demotion, forced faults and stream ownership passed",
  );
}

export async function runCarrierLanes(files: {
  readonly native: string;
  readonly wasm: string;
  readonly corpus: string;
  readonly node: string;
}): Promise<void> {
  // Disposed after the `finally` below has waited for every child; `stop` owns the signals here.
  using folder = scratchDir("pjr-carrier-lanes-");
  const scratch = folder.path;
  const children: ReturnType<typeof Bun.spawn>[] = [];
  const cancellation = new AbortController();
  const stop = () => {
    cancellation.abort();
  };
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
  try {
    const packages = installedNativePackages();
    assert.ok(packages.length > 0, "carrier qualification requires a supported native target");
    await Promise.all(
      packages.map(async (name) => {
        const directory = join(scratch, "node_modules", name);
        await mkdir(directory, { recursive: true });
        await Promise.all([
          writeFile(
            join(directory, "package.json"),
            JSON.stringify({ name, exports: "./engine.node" }),
          ),
          copyFile(files.native, join(directory, "engine.node")),
        ]);
      }),
    );
    await writeFile(join(scratch, "package.json"), '{"type":"module"}');
    const entry = join(scratch, "entry.ts");
    await writeFile(
      entry,
      `
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { NativeEngine } from ${JSON.stringify(resolve("rust/js-adapters/src/native-engine"))};
import { WasmEngine } from ${JSON.stringify(resolve("rust/js-adapters/src/wasm-engine"))};
import { createNativeLadder } from ${JSON.stringify(resolve("rust/js-adapters/src/native-route"))};
import { replayEngineCorpus } from ${JSON.stringify(resolve("scripts/rust/wasm-corpus"))};
import { qualifyEngineLadder } from ${JSON.stringify(resolve("scripts/rust/engine-ladder"))};
const [artifact, wasm, contract, mode] = process.argv.slice(2);
assert.ok(artifact && wasm && contract);
if (mode === "crash") {
  const loaded = NativeEngine.load(artifact);
  assert.ok(loaded.ok);
  assert.ok(loaded.value.parse('{"a":1}').ok);
  await new Promise((resolve, reject) => process.stdout.write("carrier: native entry reached\\n", (error) => error ? reject(error) : resolve(undefined)));
  process.kill(process.pid, "SIGKILL");
} else {
  let portable;
  const engine = createNativeLadder(async () => WasmEngine.load(await (portable ??= readFile(wasm).then((bytes) => WebAssembly.compile(bytes)))), mode === "wasm" ? "wasm" : undefined);
  try {
    assert.ok((await engine.parse('{"a":1}')).ok);
    assert.equal(engine.status.carrier, mode === "wasm" ? "wasm" : process.versions.bun === undefined ? "napi" : "bunFfi");
    if (mode === "auto") await qualifyEngineLadder(artifact, (faulted) => replayEngineCorpus(faulted, contract, "fault-ladder"));
    await replayEngineCorpus(engine, contract, mode);
    assert.deepEqual(engine.status.demotions, [], "unexpected carrier demotion");
  }
  finally { assert.ok(await engine.close()); }
  console.log("carrier: complete");
}
`,
    );
    const built = await Bun.build({ entrypoints: [entry], target: "node", outdir: scratch });
    assert.ok(built.success, "carrier lane entry must build");
    const program = built.outputs.find((output) => output.kind === "entry-point")?.path;
    assert.ok(
      program !== undefined && program.length > 0,
      "carrier lane build must emit its entry",
    );
    const artifact = join(scratch, "engine.node");
    await copyFile(files.native, artifact);
    const lanes = [process.execPath, files.node].flatMap((runtime) =>
      ["crash", "auto", "wasm"].map((mode) => ({ runtime, mode })),
    );
    const results = await Promise.allSettled(
      lanes.map(async ({ runtime, mode }) => {
        const name = `${runtime === process.execPath ? "bun" : "node"}:${mode}`;
        const child = Bun.spawn(
          [
            runtime,
            ...(runtime === files.node ? ["--experimental-ffi"] : []),
            program,
            artifact,
            files.wasm,
            files.corpus,
            mode,
          ],
          {
            cwd: scratch,
            stdout: "pipe",
            stderr: "pipe",
            timeout: LANE_DEADLINE_MS,
            signal: cancellation.signal,
          },
        );
        children.push(child);
        const [code, stdout, stderr] = await Promise.all([
          child.exited,
          new Response(child.stdout).text(),
          new Response(child.stderr).text(),
        ]);
        if (mode === "crash") {
          assert.ok(
            code !== 0 &&
              child.signalCode === "SIGKILL" &&
              stdout.includes("carrier: native entry reached"),
            `${name}: crash did not reach native entry\n${stdout}\n${stderr}`,
          );
        } else
          assert.ok(
            code === 0 && stdout.includes("carrier: complete"),
            `${name}: replay failed (${code})\n${stdout}\n${stderr}`,
          );
        console.log(
          `${name}: ${mode === "crash" ? "child death contained" : "recorded replay passed"}`,
        );
        if (mode !== "crash") console.log(stdout.trimEnd());
      }),
    );
    // A failed lane never suppresses another carrier's evidence.
    for (const result of results) if (result.status === "rejected") throw result.reason;
  } finally {
    process.removeListener("SIGINT", stop);
    process.removeListener("SIGTERM", stop);
    await Promise.all(
      children.map(async (child) => {
        if (child.exitCode === null) child.kill();
        await child.exited;
      }),
    );
  }
}
