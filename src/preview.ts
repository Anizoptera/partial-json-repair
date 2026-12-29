// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonSnapshotResult, AzaJsonStreamPreview } from "./parser";
import type { AzaJsonPreviewFeature, AzaJsonSchedulingFailure } from "./types";
import { sharedView } from "./snapshot-shared";

/** The feature owns its cadence; ordinary streams import none of its clocks or snapshot work. */
export type PreviewFeature = AzaJsonPreviewFeature & {
  readonly schedule: typeof createPublication;
  readonly create: (
    snapshot: () => AzaJsonSnapshotResult,
    nextValueIndex: () => number,
    publicationMilliseconds?: number,
    publicationKind?: "live",
  ) => {
    update: (flush: boolean) => AzaJsonStreamPreview | undefined;
    resume: () => void;
    wait: <Value>(
      input: Promise<Value>,
    ) => AsyncGenerator<AzaJsonStreamPreview, Value | AzaJsonSchedulingFailure>;
  };
};

type Publication<Update> = {
  update: (flush: boolean) => Update | undefined;
  resume: () => void;
  wait: <Value>(input: Promise<Value>) => AsyncGenerator<Update, Value | AzaJsonSchedulingFailure>;
};

// Recovery owns root identity and failures; the shared clock only schedules an eligible reading.
export const createPreview = (
  snapshot: () => AzaJsonSnapshotResult,
  nextValueIndex: () => number,
  publicationMilliseconds?: number,
  publicationKind?: "live",
): Publication<AzaJsonStreamPreview> =>
  createPublication(() => {
    // Closed candidates still need lookahead; suppress only roots already delivered as outcomes.
    const outcome = snapshot();
    if (outcome.ok) {
      const value = outcome.value;
      if (value === undefined || value.valueIndex < nextValueIndex()) return undefined;
      return { kind: publicationKind ?? "preview", outcome: { ok: true, ...value } };
    }
    const recovery = outcome.failure.recovered;
    if (recovery === undefined) return undefined;
    if (
      outcome.failure.kind === "policy-refused" &&
      outcome.failure.issue.valueIndex < nextValueIndex()
    )
      return undefined;
    return { kind: publicationKind ?? "preview", outcome };
  }, publicationMilliseconds);

export const createPublication = <Update>(
  readUpdate: () => Update | undefined,
  publicationMilliseconds = 4,
): Publication<Update> => {
  let deliveredAt: number | undefined;
  let dirty = false;
  const read = (flush: boolean): Update | undefined => {
    const now = performance.now();
    // Coalesce copying across scanner slices and ready chunks; input boundaries are not frames.
    if (
      !dirty ||
      (!flush && deliveredAt !== undefined && now - deliveredAt < publicationMilliseconds)
    )
      return undefined;
    dirty = false;
    const update = readUpdate();
    if (update === undefined) return undefined;
    deliveredAt = performance.now();
    return update;
  };
  return {
    resume() {
      // Time spent handling an update is not progress toward producing another one.
      // Otherwise a costly consumer triggers a fresh full snapshot after every scanner slice.
      deliveredAt = performance.now();
    },
    update(flush) {
      dirty = true;
      return read(flush);
    },
    async *wait<Value>(input: Promise<Value>) {
      if (!dirty) return input;
      // One race per input read: after a trailing preview, await the same read directly.
      // Repeated races against an unsettled read would retain an unbounded chain of reactions.
      const pending = input.then(
        (value) => ({ kind: "input", value }) as const,
        (cause: unknown) => ({ kind: "error", cause }) as const,
      );
      let timer: ReturnType<typeof setTimeout> | undefined;
      let step;
      try {
        // The timer publishes known dirty data, never decides whether upstream input is ready.
        step = await Promise.race([
          pending,
          new Promise<{ kind: "flush" } | AzaJsonSchedulingFailure>((resolve) => {
            // Native timers clamp oversized delays to a short wait. Rearm the same owned timer
            // without publishing early; input completion still cancels it through the race.
            // recursion bounded: each timer callback starts a fresh host stack; synchronous depth is one.
            const schedule = () => {
              const remaining = Math.max(
                0,
                publicationMilliseconds - (performance.now() - (deliveredAt ?? 0)),
              );
              if (remaining === 0) {
                resolve({ kind: "flush" });
                return;
              }
              try {
                // Recheck elapsed time after native rounding as well as long-delay clamping.
                timer = setTimeout(schedule, Math.min(0x7fffffff, remaining));
              } catch (cause) {
                resolve({ kind: "scheduling-failed", cause });
              }
            };
            schedule();
          }),
        ]);
      } catch (cause) {
        return { kind: "scheduling-failed", cause };
      } finally {
        if (timer !== undefined) clearTimeout(timer);
      }
      if (step.kind === "scheduling-failed") return step;
      if (step.kind === "flush") {
        const update = read(true);
        if (update !== undefined) {
          yield update;
          deliveredAt = performance.now();
        }
        step = await pending;
      }
      if (step.kind === "error") throw step.cause;
      return step.value;
    },
  };
};

export const automaticPreview: AzaJsonPreviewFeature<typeof sharedView> =
  /* @__PURE__ */ Object.freeze({
    feature: "preview",
    view: sharedView,
    create: createPreview,
    schedule: createPublication,
  } satisfies PreviewFeature);
