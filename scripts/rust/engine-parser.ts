// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { AzaJsonEngineParser } from "../../rust/js-adapters/src/engine-parser";
import type {
  AzaJsonConfiguredEngine,
  AzaJsonEngineStream,
} from "../../rust/js-adapters/src/engine-parser";
import { initParser as initWasm } from "../../rust/js-adapters/src/wasm";
import { initParser as initNodeWasm } from "../../rust/js-adapters/src/wasm-node";
import { resolveOptions } from "../../src/options";
import type { AzaJsonParserOptions } from "../../src/options";
import { diagnostics, findJsonSpan, parse, parseMany, repair, select } from "../../src/index";

/** Real configured calls must survive caller mutation, overrides and disposal without fallback. */
export function qualifyEngineParser(engine: AzaJsonConfiguredEngine): void {
  qualifyTermination(engine);
  qualifyCooperativeCalls(engine);
  const options = { diagnostics, cutSuffix: "…", allowTrailingComma: true };
  let captured: AzaJsonParserOptions = {};
  const resolved = resolveOptions(options, undefined, (settings) => {
    captured = settings;
  });
  const configured = engine.configureResolved(resolved);
  assert.ok(configured.ok, "facade configuration");
  const parser = new AzaJsonEngineParser(configured.value, resolved, captured);
  try {
    options.allowTrailingComma = false;
    const input = '[{"a":"x"},]';
    for (const source of [input, new TextEncoder().encode(input)]) {
      assert.deepEqual(parser.parse(source), parse(source, captured));
      assert.deepEqual(parser.repair(source), repair(source, captured));
      assert.deepEqual(parser.findJsonSpan(source), findJsonSpan(source, captured));
      assert.deepEqual([...parser.parseMany(source)], [...parseMany(source, captured)]);
      const refused = parser.parse(source, {
        recover: { "trailing-comma": false },
        diagnostics: false,
      });
      assert.ok(!refused.ok && refused.failure.kind === "policy-refused");
      assert.ok(!("diagnostics" in refused));
      assert.ok(parser.parse(source).ok, "override changed the shared configuration");
    }
    const left = parser.createStreamParser({ view: "owned" });
    const right = parser.createStreamParser();
    assert.ok(left.ok && right.ok, "independent facade streams");
    try {
      left.value.feed('{"a":"x');
      right.value.feed('{"b":2');
      assert.deepEqual(
        left.value.end().map((item) => ("ok" in item && item.ok ? item.value : item)),
        [{ a: "x…" }],
      );
      assert.deepEqual(
        right.value.end().map((item) => ("ok" in item && item.ok ? item.value : item)),
        [{ b: 2 }],
      );
    } finally {
      assert.notEqual(left.value.close(), false);
      assert.notEqual(right.value.close(), false);
    }
    for (const mode of [{}, { view: "owned" }, { summary: true, view: "shared" }] as const) {
      const created = parser.createStreamParser(mode);
      assert.ok(created.ok, "stop receipt configuration");
      const stream = created.value;
      try {
        assert.equal(stream.feed('{"done":1}\n').length, 1);
        assert.equal(stream.feed('{"a":"x').length, 0);
        const stopped = stream.stop();
        assert.ok(!stopped.ok && stopped.failure.kind === "aborted");
        assert.deepEqual(stopped.failure.recovered, {
          value: { a: "x…" },
          complete: false,
          cut: { path: ["a"], kind: "string" },
        });
        assert.ok(resolved.diagnostics !== false);
        assert.deepEqual(stopped.diagnostics, resolved.diagnostics.empty);
        const repeated = stream.stop();
        assert.ok(!repeated.ok && repeated.failure.kind === "aborted");
        assert.equal(repeated.failure.recovered, undefined, "stop repeated a delivered root");
      } finally {
        assert.notEqual(stream.close(), false);
      }
      for (const items of [stream.feed("{}"), stream.feedSlice("{}", 0, true), stream.end()]) {
        const first = items[0];
        assert.ok(first !== undefined && "ok" in first && !first.ok);
        assert.equal(
          first.failure.kind,
          "engine-protocol-failed",
          "released stream reached its host binding",
        );
      }
      const stopped = stream.stop();
      assert.equal(stopped.failure.kind, "engine-protocol-failed");
      const view = stream.snapshot?.();
      if (view !== undefined) assert.ok(!view.ok && view.failure.kind === "engine-protocol-failed");
      const summary = stream.summary?.();
      if (summary !== undefined)
        assert.ok(
          "ok" in summary && !summary.ok && summary.failure.kind === "engine-protocol-failed",
        );
    }
    const close = parser.close;
    assert.ok(close().ok, "detached cleanup");
    assert.equal(close(), close(), "cleanup must retain its first outcome");
    const closed = parser.parse("{}");
    assert.ok(!closed.ok && closed.failure.kind === "parser-closed");
    assert.throws(
      () => Reflect.apply(parser.parse.bind(parser), undefined, ["{}", { maxDepth: "bad" }]),
      TypeError,
    );
  } finally {
    assert.ok(parser.close().ok);
  }
}

function qualifyCooperativeCalls(engine: AzaJsonConfiguredEngine): void {
  const text = '{"a":"' + "hé".repeat(10_000) + '","a":2,} {"later":3}';
  for (const selection of [false, select([["a"], ["later"]], { occurrences: true })] as const) {
    const settings = { diagnostics, select: selection };
    for (const operation of ["parse", "repair", "findJsonSpan", "parseMany"] as const) {
      for (const source of [text, new TextEncoder().encode(text)]) {
        const configured = engine.configureResolved(resolveOptions(settings));
        assert.ok(configured.ok);
        const created = configured.value.createStream({ cooperative: operation });
        assert.ok(created.ok);
        const stream: AzaJsonEngineStream = created.value;
        try {
          assert.ok(stream.advance, "cooperative mode omitted its checkpoint reader");
          assert.equal(stream.feed(source).length, 0, "attachment must not parse input");
          assert.ok(configured.value.close(), "pending calls must own their configuration");
          const actual = [];
          let checkpoints = 0;
          for (;;) {
            const step = stream.advance();
            if (step.kind === "checkpoint") checkpoints++;
            else if (step.kind === "complete") break;
            else {
              actual.push(step.outcome);
              if (step.complete) break;
            }
          }
          const expected =
            operation === "parseMany"
              ? [...parseMany(source, settings)]
              : [
                  operation === "repair"
                    ? repair(source, settings)
                    : operation === "findJsonSpan"
                      ? findJsonSpan(source, settings)
                      : parse(source, settings),
                ];
          assert.deepEqual(
            actual,
            expected,
            `${operation}: foreign checkpoint changed whole-input recovery`,
          );
          assert.ok(checkpoints > 0, "must expose work before a large root finishes");
          assert.equal(stream.closed, true, "terminal delivery must release the operation");
        } finally {
          assert.notEqual(stream.close(), false);
          configured.value.close();
        }
      }
    }
  }
}

function qualifyTermination(engine: AzaJsonConfiguredEngine): void {
  // The same refusal remains recoverable by default and becomes terminal at the caller's budget.
  for (const maxErrors of [Infinity, 1]) {
    const configured = engine.configureResolved(
      // A refusal Rust can express: it has no `allowTrailingComma` field, so that option is refused
      // at configuration, before any stream exists to refuse the input.
      resolveOptions({ recover: { "trailing-comma": false }, maxErrors }),
    );
    assert.ok(configured.ok);
    try {
      const created = configured.value.createStream();
      assert.ok(created.ok);
      const stream = created.value;
      try {
        assert.equal(stream.closed, false);
        assert.equal(stream.feed(" ").length, 0);
        assert.equal(stream.closed, false, "an empty batch is not terminal");
        const refused = stream.feed('{"a":1,}\n')[0];
        assert.ok(refused !== undefined && "ok" in refused && !refused.ok);
        assert.equal(refused.failure.kind, "policy-refused");
        assert.equal(stream.closed, maxErrors === 1, "refusal lost its terminal state");
        if (maxErrors === Infinity) {
          const later = stream.feed('{"b":2}\n')[0];
          assert.ok(later !== undefined && "ok" in later && later.ok);
          assert.deepEqual(later.value, { b: 2 });
          stream.end();
          assert.equal(stream.closed, true, "empty EOF batch must be terminal");
        }
      } finally {
        stream.close();
      }
    } finally {
      assert.ok(configured.value.close());
    }
  }
}

/** Both source loaders use the same configured facade and accept an already compiled module. */
export async function qualifyWasmParser(module: WebAssembly.Module): Promise<void> {
  await Promise.all(
    [initWasm, initNodeWasm].map(async (initialize) => {
      const loaded = await initialize(module);
      assert.ok(loaded.ok, "standalone WASM initialization");
      try {
        const parsed = loaded.value.parse('{"a":1}');
        assert.ok(parsed.ok);
        assert.deepEqual(parsed.value, { a: 1 });
      } finally {
        assert.ok(loaded.value.close().ok);
      }
      await assert.rejects(async () => {
        await Reflect.apply(initialize, undefined, [module, { maxDepth: "bad" }]);
      }, TypeError);
    }),
  );
}
