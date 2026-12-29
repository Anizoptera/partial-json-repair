// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { AzaJsonEngineParser } from "../../rust/js-adapters/src/engine-parser";
import type { AzaJsonConfiguredEngine } from "../../rust/js-adapters/src/engine-parser";
import {
  decodedFragments,
  diagnostics,
  parseStream,
  select,
  sourceFragments,
} from "../../src/index";
import { fragmentContract } from "../corpus/observe";
import { resolveOptions } from "../../src/options";
import type { AzaJsonParserOptions } from "../../src/options";
import type { EngineStreamOptions } from "../../rust/js-adapters/src/engine-configuration";

async function joinChecks(checks: readonly Promise<void>[]): Promise<void> {
  // Join every live stream before its owning engine is released, even when a sibling fails.
  const results = await Promise.allSettled(checks);
  const failures = results.flatMap((result): unknown[] =>
    result.status === "rejected" ? [result.reason] : [],
  );
  if (failures.length > 0) throw new AggregateError(failures, "Engine source qualification failed");
}

export async function qualifyEngineSource(engine: AzaJsonConfiguredEngine): Promise<void> {
  // Compare real source ownership and failed recovery, not just manually fed byte batches.
  await joinChecks(
    [undefined, select([["a"], ["b"]]), select([["a"], ["b"]], { occurrences: true })].map(
      async (selection) => {
        const settings: AzaJsonParserOptions = {
          diagnostics,
          cutSuffix: "…",
          ...(selection === undefined ? {} : { select: selection }),
        };
        const resolved = resolveOptions(settings);
        const configured = engine.configureResolved(resolved);
        assert.ok(configured.ok);
        const parser = new AzaJsonEngineParser(configured.value, resolved, settings);
        try {
          await joinChecks(
            (["eof", "source", "abort", "buffered-abort"] as const).flatMap((ending) =>
              [false, true].map(async (bytes) => {
                const sourceCause = new Error("source failed");
                const run = async (native: boolean) => {
                  const stop = new AbortController();
                  let released = false;
                  function* source() {
                    try {
                      const prefix = '{"a":1,"b":2}\n{"a":"x';
                      yield bytes ? new TextEncoder().encode(prefix) : prefix;
                      if (ending === "source") throw sourceCause;
                      if (ending === "abort") stop.abort("stop");
                      if (ending === "eof")
                        yield bytes ? new TextEncoder().encode('y"}\n') : 'y"}\n';
                    } finally {
                      released = true;
                    }
                  }
                  const mode: EngineStreamOptions = { summary: true };
                  const call = native
                    ? parser.parseStream(source(), mode, stop.signal)
                    : parseStream(source(), { ...settings, summary: true, signal: stop.signal });
                  const outcomes: object[] = [];
                  try {
                    for await (const item of call) {
                      outcomes.push(item);
                      if (ending === "buffered-abort") stop.abort("stop");
                    }
                    assert.equal(released, true, "source cleanup was skipped");
                  } finally {
                    assert.ok((await call.close()).ok);
                  }
                  return outcomes;
                };
                const compared = await Promise.allSettled([run(true), run(false)]);
                const [native, control] = compared;
                if (native.status === "rejected" || control.status === "rejected")
                  throw new AggregateError(
                    compared.flatMap((result): unknown[] =>
                      result.status === "rejected" ? [result.reason] : [],
                    ),
                    "Source comparison failed",
                  );
                const actual = native.value;
                const expected = control.value;
                if (
                  ending === "buffered-abort" &&
                  (selection === undefined || resolved.occurrences)
                ) {
                  // A native batch has scanned its received prefix before JS can cancel at delivery.
                  // Preserve that extra recovery as failed data, never repeat the completed first root.
                  assert.deepEqual(actual[0], expected[0]);
                  if (selection === undefined) assert.deepEqual(actual.at(-1), expected.at(-1));
                  else
                    assert.deepEqual(actual.at(-1), {
                      kind: "summary",
                      complete: false,
                      roots: 1,
                      matches: 2,
                      unmatched: [],
                    });
                  const item = actual[1];
                  assert.ok(
                    item !== undefined &&
                      "failure" in item &&
                      typeof item.failure === "object" &&
                      item.failure !== null,
                  );
                  assert.ok("recovered" in item.failure);
                  assert.ok("kind" in item.failure && item.failure.kind === "aborted");
                  assert.deepEqual(
                    item.failure.recovered,
                    selection === undefined
                      ? {
                          value: { a: "x…" },
                          complete: false,
                          cut: { path: ["a"], kind: "string" },
                        }
                      : {
                          value: [
                            {
                              value: 2,
                              valueIndex: 0,
                              path: ["b"],
                              selectors: [1],
                              span: {
                                start: { chunk: 0, offset: 11, unit: bytes ? "byte" : "utf16" },
                                end: { chunk: 0, offset: 12, unit: bytes ? "byte" : "utf16" },
                              },
                            },
                          ],
                          complete: true,
                        },
                  );
                  assert.equal(actual.length, expected.length);
                } else
                  assert.deepEqual(actual, expected, `${ending}: source-driver outcome differs`);
              }),
            ),
          );
        } finally {
          assert.ok(parser.close().ok);
        }
      },
    ),
  );
  await joinChecks([
    qualifyFragments(engine),
    qualifyViews(engine),
    qualifySourceTermination(engine),
  ]);
}

async function qualifyFragments(engine: AzaJsonConfiguredEngine): Promise<void> {
  await joinChecks(
    [decodedFragments, sourceFragments].map(async (fragments) => {
      const settings = { diagnostics, select: select([["a"]]) };
      const resolved = resolveOptions(settings);
      const configured = engine.configureResolved(resolved);
      assert.ok(configured.ok);
      const parser = new AzaJsonEngineParser(configured.value, resolved, settings);
      const chunks = ['{"a":"x\\', 'ny"}\n'];
      const call = parser.parseStream(chunks, {
        summary: true,
        fragments: fragments === decodedFragments ? true : sourceFragments,
      });
      const control = parseStream(chunks, {
        ...settings,
        select: select([["a"]], { fragments }),
        summary: true,
      });
      try {
        assert.deepEqual(
          fragmentContract(await Array.fromAsync(call)),
          fragmentContract(await Array.fromAsync(control)),
        );
      } finally {
        await Promise.all([call.close(), control.close()]);
        assert.ok(parser.close().ok);
      }
    }),
  );
}

async function qualifyViews(engine: AzaJsonConfiguredEngine): Promise<void> {
  await joinChecks(
    (["owned", "shared"] as const).map(async (view) => {
      const settings = { cutSuffix: "…" };
      const resolved = resolveOptions(settings);
      const configured = engine.configureResolved(resolved);
      assert.ok(configured.ok);
      const parser = new AzaJsonEngineParser(configured.value, resolved, settings);
      const stop = new AbortController();
      const waiting = Promise.withResolvers<void>();
      const finish = Promise.withResolvers<void>();
      let released = false;
      async function* source() {
        try {
          yield '{"done":{"n":1},"a":"x';
          waiting.resolve();
          await finish.promise;
        } finally {
          released = true;
        }
      }
      const call = parser.parseStream(source(), { view }, stop.signal);
      const reading = call.next();
      try {
        await waiting.promise;
        const held = call.snapshot?.();
        assert.ok(held?.ok === true && held.value !== undefined);
        assert.deepEqual(held.value.value, { done: { n: 1 }, a: "x…" });
        stop.abort("stop");
        finish.resolve();
        const stopped = await reading;
        assert.ok(
          stopped.done !== true &&
            "ok" in stopped.value &&
            !stopped.value.ok &&
            stopped.value.failure.kind === "aborted",
        );
        assert.ok((await call.close()).ok);
        assert.equal(released, true);
        const closed = call.snapshot?.();
        assert.deepEqual(closed, held, "host disposal lost its detached view");
        if (view === "owned") {
          assert.ok(
            typeof held.value.value === "object" &&
              held.value.value !== null &&
              "a" in held.value.value,
          );
          held.value.value.a = "changed";
          assert.deepEqual(call.snapshot?.(), closed, "owned mutation changed cached recovery");
        } else {
          assert.ok(
            typeof held.value.value === "object" &&
              held.value.value !== null &&
              "done" in held.value.value,
          );
          assert.equal(Object.isFrozen(held.value.value), false, "open copies must remain private");
          assert.ok(
            Object.isFrozen(held.value.value.done),
            "completed shared branches need protection",
          );
        }
      } finally {
        finish.resolve();
        await call.close();
        assert.ok(parser.close().ok);
      }
    }),
  );
}

async function qualifySourceTermination(engine: AzaJsonConfiguredEngine): Promise<void> {
  await joinChecks(
    [1, Infinity].map(async (maxErrors) => {
      const settings = { allowTrailingComma: false, maxErrors };
      const resolved = resolveOptions(settings);
      const configured = engine.configureResolved(resolved);
      assert.ok(configured.ok);
      const parser = new AzaJsonEngineParser(configured.value, resolved, settings);
      let reads = 0;
      function* source() {
        reads++;
        yield '{"a":1,}\n';
        reads++;
        yield '{"b":2}\n';
      }
      const call = parser.parseStream(source());
      try {
        const items = await Array.fromAsync(call);
        assert.equal(reads, maxErrors === 1 ? 1 : 2);
        const first = items[0];
        assert.ok(
          first !== undefined &&
            "ok" in first &&
            !first.ok &&
            first.failure.kind === "policy-refused",
        );
        if (maxErrors === Infinity)
          assert.deepEqual(items.at(-1), { ok: true, value: { b: 2 }, complete: true });
      } finally {
        await call.close();
        assert.ok(parser.close().ok);
      }
      const closed = parser.parseStream({
        [Symbol.iterator]() {
          throw new Error("closed parser acquired a source");
        },
      });
      try {
        const items = await Array.fromAsync(closed);
        assert.deepEqual(items, [{ ok: false, failure: { kind: "parser-closed" } }]);
        assert.strictEqual(await closed.close(), await closed.close());
      } finally {
        await closed.close();
      }
    }),
  );
}
