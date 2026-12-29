// SPDX-License-Identifier: Apache-2.0

import { recovered } from "./parser-outcome";
import type { AzaJsonStreamItem, StreamBuild } from "./parser";
import type { AzaJsonStreamParserOptions } from "./options";
import type { Scanner } from "./scan-contract";
import type { Verdict } from "./scan-diagnostics";
import type { AzaJsonCut, AzaJsonDiagnostics, AzaJsonLimited, AzaJsonRecovery } from "./types";

export type DeliveredRoot = {
  value: unknown;
  index: number;
  verdict: Verdict | undefined;
  cut: AzaJsonCut | undefined;
  limited: readonly AzaJsonLimited[] | undefined;
  // A suspended root may have built more matches than its consumer has received.
  unread?: number;
  diagnostics?: AzaJsonDiagnostics | undefined;
};

// Stopping must preserve built data without advancing the scanner or treating the prefix as EOF.
export function recoverStream<O extends AzaJsonStreamParserOptions>(
  scanner: Scanner,
  fragments: boolean,
  last: DeliveredRoot | undefined,
  stopRecovery: (open: AzaJsonRecovery | undefined) => {
    recovered?: AzaJsonRecovery;
    diagnostics?: AzaJsonDiagnostics | undefined;
  },
  pending?: AzaJsonStreamItem<O>,
): ReturnType<StreamBuild<O>["recovery"]> {
  const diagnostics =
    pending !== undefined && "diagnostics" in pending ? pending.diagnostics : undefined;
  if (pending !== undefined && "ok" in pending && !pending.ok && "recovered" in pending.failure) {
    const held = pending.failure.recovered;
    return held === undefined ? { diagnostics } : { recovered: held, diagnostics };
  }
  if (pending !== undefined && !("kind" in pending) && pending.ok) {
    if (!scanner.selecting)
      return { recovered: recovered(pending.value, last?.cut, last?.limited), diagnostics };
    if (Array.isArray(last?.value)) {
      // Match identity locates the unread suffix without charging every successful delivery.
      const matches: readonly unknown[] = last.value;
      const index = matches.indexOf(pending.value);
      if (index >= 0)
        return { recovered: recovered(matches.slice(index), last.cut, last.limited), diagnostics };
    }
  }
  if (
    pending === undefined &&
    last?.unread !== undefined &&
    Array.isArray(last.value) &&
    last.unread < last.value.length
  ) {
    // Cancellation can occur while the first match's yield is suspended, before a pending item exists.
    return {
      recovered: recovered(last.value.slice(last.unread), last.cut, last.limited),
      diagnostics: last.diagnostics,
    };
  }
  // Cancellation transfers decoded text without EOF repair, just as a storage-bound stop does.
  if (!fragments) scanner.stopPending();
  return stopRecovery(scanner.recovery());
}
