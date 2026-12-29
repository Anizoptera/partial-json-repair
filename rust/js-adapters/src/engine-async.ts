// SPDX-License-Identifier: Apache-2.0

/** Adapt foreign checkpoints to the shared executor without importing another recovery engine. */
import type { wholeOperation } from "../../../src/whole-operation";
import { bareFailure, shaped } from "../../../src/parser-outcome";
import { cleanupOutcome } from "../../../src/async-operation";
import { readStop } from "../../../src/stop-signal";
import { byteSlice, describeInput, isBytes } from "../../../src/transport";
import type { AzaJsonEngineStream, AzaJsonConfiguredEngine } from "./engine-parser";
import type { AzaJsonCleanupFailure, AzaJsonSchedulingFailure } from "../../../src/types";

export const createEngineWholeOperation = (
  engine: AzaJsonConfiguredEngine,
): typeof wholeOperation =>
  function* (operation, input, settings, signal, _units, retain) {
    const initial = readStop(signal);
    if (initial !== undefined) return shaped(bareFailure(initial, settings.diagnostics));
    if (typeof input !== "string" && !isBytes(input))
      return shaped(
        bareFailure(
          { kind: "invalid-input", received: describeInput(input) },
          settings.diagnostics,
        ),
      );
    const configured = engine.configureResolved(settings);
    if (!configured.ok) return shaped(bareFailure(configured.failure, settings.diagnostics));
    const kind =
      typeof operation === "function"
        ? "parseMany"
        : typeof operation === "string"
          ? operation
          : operation.kind;
    const created = configured.value.createStream({ cooperative: kind });
    const parentReleased = configured.value.close();
    if (!created.ok) {
      const failed = bareFailure(created.failure, settings.diagnostics);
      return shaped(
        parentReleased
          ? failed
          : cleanupOutcome(failed, new Error("Engine configuration release failed")),
      );
    }
    const stream: AzaJsonEngineStream = created.value;
    let released = false;
    let primary: { readonly cause: unknown } | undefined;
    const release = (): AzaJsonCleanupFailure | undefined => {
      if (released) return undefined;
      released = true;
      try {
        if (stream.close() === false)
          return { kind: "cleanup-failed", cause: new Error("Engine operation release failed") };
      } catch (cause) {
        return { kind: "cleanup-failed", cause };
      }
      return undefined;
    };
    const finish = (outcome: Parameters<typeof cleanupOutcome>[0]) => {
      const failed = release();
      return shaped(failed === undefined ? outcome : cleanupOutcome(outcome, failed.cause));
    };
    try {
      if (!parentReleased)
        return finish(
          bareFailure(
            { kind: "cleanup-failed", cause: new Error("Engine configuration release failed") },
            settings.diagnostics,
          ),
        );
      const advance = stream.advance;
      if (advance === undefined)
        return finish(
          bareFailure(
            { kind: "engine-protocol-failed", reason: "malformed-response" },
            settings.diagnostics,
          ),
        );
      // Normalize a byte window through native slots before the encoder touches its properties.
      const acknowledged = stream.feed(typeof input === "string" ? input : byteSlice(input, 0));
      if (acknowledged.length !== 0)
        return finish(
          bareFailure(
            { kind: "engine-protocol-failed", reason: "malformed-response" },
            settings.diagnostics,
          ),
        );
      let stopped: ReturnType<typeof readStop> | AzaJsonSchedulingFailure;
      for (;;) {
        stopped ??= readStop(signal);
        if (stopped !== undefined) {
          const captured = stream.stop();
          if (captured.failure.kind !== "aborted")
            return finish(
              cleanupOutcome(bareFailure(stopped, settings.diagnostics), captured.failure),
            );
          const recovery = captured.failure.recovered;
          if (recovery !== undefined) retain?.(recovery);
          return finish({
            ...captured,
            failure: { ...stopped, ...(recovery === undefined ? {} : { recovered: recovery }) },
          });
        }
        const step = advance();
        if (step.kind === "complete") {
          const failed = release();
          return failed === undefined
            ? undefined
            : shaped(bareFailure(failed, settings.diagnostics));
        }
        if (step.kind === "checkpoint") stopped = yield { kind: "checkpoint" };
        else if (step.complete) return finish(step.outcome);
        else stopped = yield { kind: "item", value: shaped(step.outcome), terminal: false };
      }
    } catch (cause) {
      // Iterator.throw carries the consumer's cause, including undefined; release must preserve it.
      primary = { cause };
      throw cause;
    } finally {
      const failed = release();
      if (failed !== undefined) {
        if (primary !== undefined)
          throw new AggregateError(
            [primary.cause, failed.cause],
            "Consumer and engine cleanup failed",
            { cause: failed.cause },
          );
        throw new Error("Engine operation cleanup failed", { cause: failed.cause });
      }
    }
  };
