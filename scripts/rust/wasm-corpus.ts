// SPDX-License-Identifier: Apache-2.0

/** Replay parse, repair, span and streaming observations through the production byte ABI. */
import { readFile } from "node:fs/promises";
import assert from "node:assert/strict";
import { instantiateWasm } from "../../rust/bench/wasm";
import { encodeEngineConfiguration } from "../../rust/js-adapters/src/engine-configuration";
import type { EngineStreamOptions } from "../../rust/js-adapters/src/engine-configuration";
import { encodeEngineRequest } from "../../rust/js-adapters/src/engine-request";
import { decodeEngineResponse } from "../../rust/js-adapters/src/engine-wire";
import { NativeEngine } from "../../rust/js-adapters/src/native-engine";
import type { NativeAsyncOperation } from "../../rust/js-adapters/src/native-engine";
import type { AzaJsonStopSignal } from "../../src/stop-signal";
import { loadBunFfi } from "../../rust/js-adapters/src/bun-ffi";
import { loadDenoFfi } from "../../rust/js-adapters/src/deno-ffi";
import { loadNodeFfi } from "../../rust/js-adapters/src/node-ffi";
import { WasmEngine } from "../../rust/js-adapters/src/wasm-engine";
import type { EngineLadder } from "../../rust/js-adapters/src/engine-ladder";
import { resolveOptions } from "../../src/options";
import { sourceFragments } from "../../src/index";
import { canonical } from "../corpus/canonical";
import { qualifyEngineLadder } from "./engine-ladder";
import { qualifyEngineParser, qualifyWasmParser } from "./engine-parser";
import { qualifyEngineSource } from "./engine-source";
import { WHOLE_VERBS, streamSurfaces, wholeInputOf } from "../corpus/observe";
import type { Case } from "../corpus/observe";
import { featuresOf } from "../corpus/profile";
import type { CorpusOptions } from "../corpus/profile";
import { contractHeader } from "../corpus/selectors";

type Row = Case & { readonly p: number; readonly observed: Readonly<Record<string, string>> };
const surfaces: readonly string[] = [
  ...WHOLE_VERBS.map(([surface]) => surface),
  "fed",
  "ended",
  "boundaries",
  "views",
];

export async function replayWasmCorpus(artifact: string, contract: string): Promise<void> {
  const module = await WebAssembly.compile(new Uint8Array(await readFile(artifact)));
  await qualifyWasmParser(module);
  const wasm = await instantiateWasm(module);
  qualifyOwnership(wasm);
  qualifyDepth(wasm);
  const loaded = await WasmEngine.load(module);
  if (!loaded.ok) throw new Error(`wasm: engine load failed: ${loaded.failure.reason}`);
  try {
    qualifyEngineParser(loaded.value);
    await qualifyEngineSource(loaded.value);
    await replayEngineCorpus(loaded.value, contract);
  } finally {
    loaded.value.close();
  }
}

type Engine = NativeEngine | WasmEngine | EngineLadder<string>;

export async function qualifyNativeAsync(engine: NativeEngine): Promise<void> {
  await qualifyEngineSource(engine);
  const configured = engine.configure();
  assert.ok(configured.ok, "native: async qualification needs a configured parser");
  const parser = configured.value;
  try {
    if (!parser.supportsAsync()) {
      console.log(
        "native: this carrier has no background executor; async signal faults were not exercised",
      );
      return;
    }
    // Faults reach a real native executor; no canned protocol replies stand in for recovery.
    const operations = [
      "parse",
      "parseMany",
      "repair",
      "findJsonSpan",
    ] as const satisfies readonly NativeAsyncOperation[];
    const controls = await Promise.all(
      operations.map((operation) => parser.executeAsync(operation, '{"a":1}')),
    );
    for (const control of controls)
      assert.ok(("ok" in control ? [control] : control).every((item) => item.ok));
    const checks = await Promise.allSettled(
      operations.flatMap((operation, index) =>
        (["aborted", "reason", "subscribe", "notify", "detach"] as const).map(async (site) => {
          const control = controls[index];
          assert.ok(control !== undefined);
          const cause = new Error(`native signal ${site}`);
          const listeners = new Set<() => void>();
          const signal: AzaJsonStopSignal = {
            get aborted() {
              if (site === "aborted") throw cause;
              return site === "reason";
            },
            get reason() {
              throw cause;
            },
            addEventListener(_type, listener) {
              listeners.add(listener);
              if (site === "subscribe") throw cause;
              if (site === "notify") queueMicrotask(listener);
            },
            removeEventListener(_type, listener) {
              listeners.delete(listener);
              if (site === "detach") throw cause;
            },
          };
          const outcome = await parser.executeAsync(operation, '{"a":1}', signal);
          const items = "ok" in outcome ? [outcome] : outcome;
          if (site !== "notify")
            assert.equal(items.length, 1, `native: ${operation} ${site} failure envelope`);
          const item = items.at(-1);
          assert.ok(item !== undefined && !item.ok);
          if (site === "notify" && operation === "parseMany") {
            const completed = items.slice(0, -1);
            assert.deepEqual(
              completed,
              ("ok" in control ? [control] : control).slice(0, completed.length),
            );
          }
          if (site === "detach") {
            assert.equal(item.failure.kind, "cleanup-failed");
            assert.ok(item.failure.kind === "cleanup-failed" && "completed" in item.failure);
            assert.deepEqual(item.failure.completed, "ok" in control ? control : control[0]);
          } else assert.equal(item.failure.kind, "signal-failed");
          assert.ok("cause" in item.failure && item.failure.cause === cause);
          assert.equal(listeners.size, 0, `native: ${site} retained a subscription`);
        }),
      ),
    );
    // Join every native call before releasing the shared configured parser, even after a defect.
    for (const result of checks) if (result.status === "rejected") throw result.reason;
    assert.ok(parser.close());
    const closed = await parser.executeAsync("parseMany", '{"a":1}');
    assert.equal(closed.length, 1, "native: closed parseMany must retain its array envelope");
    assert.equal(closed[0]?.ok, false);
    console.log(
      "native: async signal faults preserve typed failures, completed outcomes and subscription release",
    );
  } finally {
    assert.ok(parser.close(), "native: async qualification leaked its parser");
  }
}

const closeStream = (stream: { close(): boolean | void }): boolean => stream.close() !== false;

// Not WASM-specific despite this file's name: it replays the recorded contract through ANY binding
// carrier (native FFI, napi, WASM) and compares each answer with TypeScript's recorded one.

// BROKEN: throws on the first profile the binding refuses and on the first answer that differs from
// TypeScript's recorded one; its job is the same Rust answer on every carrier, judged against bun-ffi.
export async function replayEngineCorpus(
  engine: Engine,
  contract: string,
  carrier = "wasm",
): Promise<void> {
  const text = await readFile(contract, "utf8");
  const header = contractHeader(text);
  const lines = text.trimEnd().split("\n").slice(1);
  const counts = new Map<string, number>();
  const outsideAbi = new Map<string, number>();
  const check = (row: Row, surface: string, encoded: string): void => {
    const expected = row.observed[surface];
    if (expected === undefined) throw new Error(`${carrier}: ${row.id} has no ${surface} oracle`);
    if (encoded !== expected)
      throw new Error(
        `${carrier}: ${row.id} ${surface} differs\nexpected: ${expected}\nactual: ${encoded}`,
      );
    counts.set(surface, (counts.get(surface) ?? 0) + 1);
  };

  for (const line of lines) {
    const row = JSON.parse(line) as Row;
    for (const surface of Object.keys(row.observed)) {
      if (!surfaces.includes(surface)) outsideAbi.set(surface, (outsideAbi.get(surface) ?? 0) + 1);
    }
    const profile = header.profiles[row.p];
    if (profile === undefined) throw new Error(`${carrier}: ${row.id} has no profile ${row.p}`);
    // eslint-disable-next-line no-await-in-loop -- One recorded profile owns its configured engine until every observation settles.
    const observed = await observeEngine(engine, row, profile, carrier);
    if ("unsupported" in observed)
      throw new Error(
        `${carrier}: binding refused ${observed.unsupported} on ${row.id}. This profile did not run.`,
      );
    for (const [surface, actual] of Object.entries(observed)) check(row, surface, actual);
  }
  // Require each byte-ABI delivery mode, so filtering or an empty file cannot claim conformance.
  for (const surface of surfaces) {
    const count = counts.get(surface);
    if (count === undefined) throw new Error(`${carrier}: no ${surface} observations ran`);
    console.log(`${carrier}: ${surface} ${count} recorded observations match`);
  }
  for (const [surface, count] of outsideAbi)
    console.log(
      `${carrier}: ${surface} ${count} observations are outside this byte ABI and were not replayed`,
    );
}

/**
 * One case through a binding carrier: each surface's canonical answer (the surface names
 * `observeCase` records), or the first setting the binding refuses. Shared by the recorded replay and
 * the live TypeScript-Rust comparison, so both read the engine the same way.
 */
export async function observeEngine(
  engine: Engine,
  row: Pick<Case, "id" | "text" | "bytes" | "chunks">,
  profile: CorpusOptions,
  carrier = "wasm",
): Promise<Record<string, string> | { readonly unsupported: string }> {
  const out: Record<string, string> = {};
  const { summary, view, ...settings } = featuresOf(profile);
  const options = resolveOptions(settings, undefined, undefined, row.chunks !== undefined);
  const configured: ReturnType<Engine["configureResolved"]> = engine.configureResolved(options);
  if (!configured.ok) {
    if (configured.failure.kind === "engine-unsupported-option")
      return { unsupported: configured.failure.option };
    throw new Error(`${carrier}: ${row.id} configuration failed`);
  }
  const parser = configured.value;
  let parserReleased = false;
  try {
    if (row.chunks === undefined) {
      const input = wholeInputOf(row);
      if (input === undefined) throw new Error(`${carrier}: ${row.id} has no whole input`);
      for (const [surface, verb] of WHOLE_VERBS) {
        // eslint-disable-next-line no-await-in-loop -- One recorded profile owns its configured engine until every observation settles.
        out[surface] = canonical(await parser[verb](input));
      }
    } else {
      const fragmentMode = profile.fragments !== undefined && profile.fragments !== false;
      const mode: EngineStreamOptions = fragmentMode
        ? {
            summary: summary === true,
            fragments: profile.fragments === "source" ? sourceFragments : true,
          }
        : {
            summary: summary === true,
            ...(profile.view === undefined ? {} : { view: profile.view }),
          };
      // eslint-disable-next-line no-await-in-loop -- Lazy carrier selection must settle before this source is consumed.
      const created = await parser.createStream(mode);
      if (!created.ok) throw new Error(`${carrier}: ${row.id} stream mode failed`);
      const stream = created.value;
      let streamReleased = false;
      try {
        const fed = [];
        const views = [];
        const snapshot = () => {
          if (stream.snapshot === undefined)
            throw new Error(`${carrier}: ${row.id} has no requested snapshot`);
          return stream.snapshot();
        };
        for (const chunk of row.chunks) {
          const input =
            typeof chunk === "string" ? chunk : wholeInputOf({ id: row.id, bytes: chunk.bytes });
          if (input === undefined) throw new Error(`${carrier}: ${row.id} has an invalid chunk`);
          fed.push(stream.feed(input));
          if (view !== undefined) views.push(snapshot());
        }
        const ended = stream.end();
        if (view !== undefined) views.push(snapshot());
        const streamed = streamSurfaces(
          fragmentMode,
          fed,
          ended,
          view === undefined ? undefined : views,
        );
        for (const [surface, value] of Object.entries(streamed)) out[surface] = canonical(value);
      } finally {
        streamReleased = closeStream(stream);
      }
      if (!streamReleased) throw new Error(`${carrier}: ${row.id} stream release failed`);
    }
  } finally {
    // eslint-disable-next-line no-await-in-loop -- Join owned loading before advancing to another corpus profile.
    parserReleased = await parser.close();
  }
  if (!parserReleased) throw new Error(`${carrier}: ${row.id} parser release failed`);
  return out;
}

function qualifyDepth(wasm: Awaited<ReturnType<typeof instantiateWasm>>): void {
  const depth = 100_000;
  const encoded = encodeEngineConfiguration(resolveOptions({ maxDepth: Infinity }));
  assert.ok(!("unsupported" in encoded), "wasm: maxDepth has a wire field");
  const parser = wasm.request(encoded, (buffer) => wasm.invoke("pjr_parser_create", buffer));
  assert.notEqual(parser, 0, "wasm: unlimited-depth parser configuration failed");
  let released = false;
  try {
    const source = '[{"a":'.repeat(depth / 2) + "null" + "}]".repeat(depth / 2);
    const outcome = decodeEngineResponse(
      wasm.exchange(encodeEngineRequest(source, "parse"), (buffer) =>
        wasm.invoke("pjr_parser_execute", parser, buffer),
      ),
    );
    assert.equal(outcome.ok, true, "wasm: accepted input depth must survive binary decoding");
    if (outcome.ok) {
      // Inspect iteratively too: a recursive assertion would measure the host's test stack.
      let node: unknown = outcome.value;
      for (let level = 0; level < depth / 2; level++) {
        assert.ok(Array.isArray(node), `wasm: missing array at depth ${2 * level}`);
        assert.equal(node.length, 1, "wasm: deep array changed its arity");
        const object: unknown = node[0];
        assert.ok(object !== null && typeof object === "object" && "a" in object);
        assert.deepEqual(Reflect.ownKeys(object), ["a"], "wasm: deep object changed its keys");
        node = object.a;
      }
      assert.equal(node, null, "wasm: deep leaf changed");
    }
  } finally {
    released = wasm.invoke("pjr_parser_release", parser) === 1;
  }
  assert.ok(released, "wasm: deep-value qualification leaked its parser");
  console.log("wasm: deeply nested arrays, objects and their leaf survive the byte ABI");
}

function qualifyOwnership(wasm: Awaited<ReturnType<typeof instantiateWasm>>): void {
  let releasedHandle = 0;
  const request = encodeEngineRequest('{"text":"é🦀"}', "parse");
  const response = wasm.exchange(request, (handle) => {
    releasedHandle = handle;
    const before = wasm.memory.buffer;
    // One WASM page is enough to invalidate a cached host view without a large allocation.
    wasm.memory.grow(1);
    assert.notEqual(wasm.memory.buffer, before, "wasm: growth must replace the host buffer");
    return wasm.invoke("pjr_parse", handle);
  });
  const expected = { ok: true, value: { text: "é🦀" } };
  const outcome = decodeEngineResponse(response);
  assert.equal(outcome.ok, true, "wasm: response must survive memory growth during execution");
  if (outcome.ok) assert.deepEqual(outcome.value, expected.value);
  assert.equal(
    wasm.invoke("pjr_pointer", releasedHandle),
    0,
    "wasm: response handle must be released",
  );
  assert.equal(
    wasm.invoke("pjr_length", releasedHandle),
    0,
    "wasm: released response has no length",
  );
  assert.equal(
    wasm.invoke("pjr_parse", releasedHandle),
    0,
    "wasm: stale handles must reject execution",
  );
  assert.equal(
    wasm.invoke("pjr_release", releasedHandle),
    0,
    "wasm: duplicate release must fail safely",
  );

  // A later call may reuse storage, but cannot change a response already handed to JavaScript.
  wasm.exchange(encodeEngineRequest("null", "parse"), (handle) => wasm.invoke("pjr_parse", handle));
  wasm.memory.grow(1);
  assert.deepEqual(decodeEngineResponse(response), outcome, "wasm: response bytes must be owned");

  const cause = new Error("wasm: injected request callback failure");
  assert.throws(
    () =>
      wasm.request(request, (handle) => {
        releasedHandle = handle;
        throw cause;
      }),
    (error) => error === cause,
    "wasm: cleanup must preserve the original callback failure",
  );
  assert.equal(
    wasm.invoke("pjr_pointer", releasedHandle),
    0,
    "wasm: failed callback leaked its request",
  );
  assert.equal(
    wasm.invoke("pjr_release", releasedHandle),
    0,
    "wasm: failed callback request was not released",
  );
  console.log(
    "wasm: memory growth, owned responses, stale handles and failed-request cleanup passed",
  );
}

if (import.meta.main) {
  const [, , artifact, contract, carrier = "wasm"] = process.argv;
  if (artifact === undefined || contract === undefined)
    throw new Error(
      "Usage: wasm-corpus <artifact> <contract.jsonl> [wasm|napi|bun-ffi|node-ffi|deno-ffi]",
    );
  if (carrier === "wasm") await replayWasmCorpus(artifact, contract);
  else {
    // Forced carriers never fall back: a broken rung must fail under its own name.
    const loaders = {
      napi: (specifier: string) => NativeEngine.load(specifier),
      "bun-ffi": loadBunFfi,
      "node-ffi": loadNodeFfi,
      "deno-ffi": loadDenoFfi,
    };
    if (!Object.hasOwn(loaders, carrier)) throw new Error(`Unknown engine carrier: ${carrier}`);
    const load = loaders[carrier as keyof typeof loaders];
    const loaded = load(artifact);
    if (!loaded.ok) throw new Error(`${carrier}: load failed: ${loaded.failure.reason}`);
    try {
      if (carrier === "napi")
        await qualifyEngineLadder(artifact, (engine) =>
          replayEngineCorpus(engine, contract, "fault-ladder"),
        );
      await qualifyNativeAsync(loaded.value);
      await replayEngineCorpus(loaded.value, contract, carrier);
    } finally {
      assert.ok(loaded.value.close(), `${carrier}: engine release failed`);
    }
  }
}
