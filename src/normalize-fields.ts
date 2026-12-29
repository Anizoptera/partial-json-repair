// SPDX-License-Identifier: Apache-2.0

import type { Field, Task } from "./normalize";
import type { ResolvedRule } from "./normalize-rules";
import type { Candidate } from "./normalize-source";
import { defineOwn } from "./tree";

// Queue declared fields on the same executor; own-property writes keep dangerous names as data.
export const scheduleFields = (
  rule: Extract<ResolvedRule, { readonly kind: "object" }>,
  task: Field,
  sources: readonly Candidate[],
  pending: Task[],
  empty?: () => void,
): void => {
  const target: Record<string, unknown> = {};
  if (empty === undefined) task.put(target);
  else
    pending.push({
      resume: () => {
        if (Object.keys(target).length > 0) task.put(target);
        else empty();
      },
    });
  // `pending` is a stack: push in reverse so fields run, and are inserted, in declared order.
  const names = Object.keys(rule.fields);
  for (let index = names.length - 1; index >= 0; index--) {
    const name = names[index] as string;
    const child = rule.fields[name];
    if (child !== undefined)
      pending.push({
        rule: child,
        bases: sources,
        defaults: [[name]],
        at: { parent: task.at, step: name },
        put: (value) => {
          defineOwn(target, name, value);
        },
      });
  }
};
