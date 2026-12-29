// SPDX-License-Identifier: Apache-2.0

import type { streamSettings } from "../../../src/stream-settings";
import type { AzaJsonStreamPreview } from "../../../src/parser";
import type { ResolvedOptions } from "../../../src/options";
import { bareFailure } from "../../../src/parser-outcome";
import type { AzaJsonEngineStream } from "./engine-parser";
import type { EngineStreamItem } from "./engine-wire";

export type EngineStreamControls = Pick<
  ReturnType<typeof streamSettings>,
  "pacing" | "preview" | "view"
>;
export type EngineStreamDelivery = EngineStreamItem | AzaJsonStreamPreview;

// Recovery owns eligibility; the imported publisher owns timers, coalescing and cancellation.
// Protocol failures remain ordinary typed failures, never fabricated parser refusals.
export function createEnginePreview(
  stream: AzaJsonEngineStream,
  controls: EngineStreamControls | undefined,
  settings: ResolvedOptions,
) {
  if (controls?.preview === undefined) return undefined;
  return controls.preview.schedule<EngineStreamDelivery>(() => {
    const outcome = stream.snapshot?.("undelivered");
    if (outcome === undefined)
      return bareFailure(
        { kind: "engine-protocol-failed" as const, reason: "malformed-response" as const },
        settings.diagnostics,
      );
    if (outcome.ok) {
      if (outcome.value === undefined) return undefined;
      return {
        kind: controls.view?.publicationKind ?? "preview",
        outcome: { ok: true, ...outcome.value },
      };
    }
    if (outcome.failure.kind === "engine-protocol-failed") return outcome;
    if (outcome.failure.recovered === undefined) return undefined;
    return {
      kind: controls.view?.publicationKind ?? "preview",
      outcome: { ...outcome, failure: outcome.failure },
    };
  }, controls.pacing?.publicationMilliseconds);
}
