// SPDX-License-Identifier: Apache-2.0
// test-scope: private-modules

import { expect, it } from "vitest";
import { driveItems } from "../src/transport";
import type { TransportDriver } from "../src/transport-driver";
import type { AzaJsonResult, AzaJsonStreamFailure, AzaJsonStreamSummary } from "../src/types";

type Item = AzaJsonResult<number, AzaJsonStreamFailure> | AzaJsonStreamSummary;

// Exercise the actual transport's disposal boundary: a driver may report failure or a host may throw.
for (const release of ["returned", "thrown"] as const) {
  for (const ending of ["eof", "source", "abort", "return", "unstarted"] as const) {
    it(`retains ${release} parser cleanup after ${ending} and releases the source independently`, async () => {
      const cause = new Error("parser release failed");
      const sourceCause = new Error("source failed");
      const stop = new AbortController();
      let releases = 0;
      let sourceReleased = false;
      const driver: TransportDriver<Item> = {
        parser: {
          *end() {
            yield { kind: "summary", complete: true, roots: 1, matches: 0, unmatched: [] };
          },
          close() {
            releases++;
            if (release === "thrown") throw cause;
            return { ok: false, failure: { kind: "cleanup-failed", cause } };
          },
        },
        *feedSlice() {
          yield { ok: true, value: 1 };
        },
        summary: true,
        summarise: (complete) => ({
          kind: "summary",
          complete,
          roots: 1,
          matches: 0,
          unmatched: [],
        }),
        failed: (failure) => ({ ok: false, failure }),
        closed: () => false,
        abandoned: () => false,
        recoverOpen: () => ({ recovered: { value: 2, complete: true } }),
        recovery: () => ({ recovered: { value: 2, complete: true } }),
      };
      function* source() {
        try {
          yield "{}\n";
          if (ending === "source") throw sourceCause;
          if (ending === "abort") stop.abort("stop");
        } finally {
          sourceReleased = true;
        }
      }
      const call = driveItems(driver, source(), stop.signal);
      if (ending === "return") {
        expect(await call.next()).toEqual({ done: false, value: { ok: true, value: 1 } });
        await expect(call.return?.()).rejects.toBe(cause);
        expect(sourceReleased).toBe(true);
      } else if (ending !== "unstarted") {
        const items = await Array.fromAsync(call);
        const failure = items.at(-2);
        expect(failure).toBeDefined();
        if (failure === undefined || !("ok" in failure) || failure.ok)
          throw new Error("missing failure");
        if (ending === "eof") expect(failure.failure).toEqual({ kind: "cleanup-failed", cause });
        else {
          expect(failure.failure).toEqual({
            ...(ending === "source"
              ? { kind: "source-failed", cause: sourceCause }
              : { kind: "aborted", reason: "stop" }),
            recovered: { value: 2, complete: true },
            cleanupFailure: { kind: "cleanup-failed", cause },
          });
        }
        expect(items.at(-1)).toEqual({
          kind: "summary",
          complete: false,
          roots: 1,
          matches: 0,
          unmatched: [],
        });
        expect(sourceReleased).toBe(true);
      }
      const closed = await call.close();
      expect(closed).toEqual({ ok: false, failure: { kind: "cleanup-failed", cause } });
      expect(await call.close()).toBe(closed);
      expect(releases).toBe(1);
      expect((await call.next()).done).toBe(true);
    });
  }
}
