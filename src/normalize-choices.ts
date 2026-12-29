// SPDX-License-Identifier: Apache-2.0

import type {
  Field,
  Task,
  AzaJsonNormalizationChange,
  AzaJsonNormalizationPending,
} from "./normalize";
import type { Converted } from "./normalize-convert";
import type { ResolvedRule } from "./normalize-rules";
import { convertNormalized } from "./normalize-convert";
import { appendConvertedOpen, appendSplitOpen, pathOf } from "./normalize-completion";

// Alternatives and aggregates use the ordinary executor, not nested normalize calls: source
// ownership, rule caching and completion stay shared, and accepted results already own their data.
export const scheduleChoices = (
  rule: Extract<ResolvedRule, { readonly kind: "first" | "collect" }>,
  task: Field,
  pending: Task[],
  open: AzaJsonNormalizationPending[],
  changes: AzaJsonNormalizationChange[],
): void => {
  let index = 0;
  const values: unknown[] = [];
  const collectedOpen: AzaJsonNormalizationPending[] = [];
  let fallback: { value: unknown; open: AzaJsonNormalizationPending[] } | undefined;
  const next = (): void => {
    const child = (rule.kind === "first" ? rule.first : rule.collect)[index++];
    if (child === undefined) {
      if (rule.kind === "first") {
        if (fallback !== undefined) {
          task.put(fallback.value, false);
        }
        for (const path of fallback?.open ?? collectedOpen) open.push(path);
        return;
      }
      const growing =
        collectedOpen.length > 0 || task.bases.some((source) => source.open !== undefined);
      const result: Converted =
        rule.convert === undefined
          ? { __proto__: null, ok: true as const, value: values }
          : convertNormalized(values, rule.convert, collectedOpen.length > 0);
      if (result.ok && result.present === false) {
        open.push({ path: pathOf(task.at), state: "withheld" });
        return;
      }
      // A scalar aggregate has no item paths. Failed conversion keeps the original indexed data.
      const decoded = result.ok || Object.hasOwn(result, "decoded") ? result.decoded : undefined;
      if (decoded !== undefined && decoded !== null)
        appendConvertedOpen(open, task.at, undefined, undefined, result);
      else if (
        decoded === undefined &&
        result.ok &&
        "split" in result &&
        result.split !== undefined &&
        growing &&
        Array.isArray(result.value)
      )
        appendSplitOpen(open, task.at, result.value.length, result.split);
      else if (decoded === undefined && (!result.ok || Array.isArray(result.value)))
        for (const path of collectedOpen) open.push(path);
      if (growing && (decoded === undefined || decoded === null))
        open.push({ path: pathOf(task.at), state: "open" });
      const recovered =
        !result.ok && Object.hasOwn(result, "recovered") ? result.recovered : undefined;
      task.put(
        result.ok ? result.value : recovered === undefined ? values : recovered.value,
        result.ok,
      );
      if (rule.convert !== undefined && rule.convert.length > 0)
        changes.push({
          ...(result.ok
            ? { kind: "convert" as const }
            : { kind: "conversion-failed" as const, ...result.failure }),
          path: pathOf(task.at),
          sources: task.bases.map((source) => pathOf(source.at)),
        });
      return;
    }
    let result: { value: unknown; usable: boolean } | undefined;
    const start = open.length;
    pending.push(
      {
        resume: () => {
          const branchOpen = open.splice(start);
          if (result !== undefined && result.usable) {
            if (rule.kind === "first") {
              task.put(result.value);
              for (const path of branchOpen) open.push(path);
              return;
            }
            for (const entry of branchOpen) {
              const prefix = pathOf(task.at);
              collectedOpen.push({
                path: [...prefix, values.length, ...entry.path.slice(prefix.length)],
                state: entry.state,
              });
            }
            values.push(result.value);
          } else if (rule.kind === "first" && result !== undefined && fallback === undefined) {
            fallback = { value: result.value, open: branchOpen };
          }
          if (rule.kind === "first" && result === undefined)
            for (const path of branchOpen) collectedOpen.push(path);
          pending.push({ resume: next });
        },
      },
      {
        ...task,
        rule: child,
        defaults: task.defaults,
        put: (value, usable = true) => {
          result = { value, usable };
        },
      },
    );
  };
  pending.push({ resume: next });
};
