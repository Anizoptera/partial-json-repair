// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonCut, AzaJsonSourcePath } from "./types";
import type { Completion, Trail } from "./normalize-completion";
import { descendCompletion, isWithheld } from "./normalize-completion";

export type Candidate = {
  readonly value: unknown;
  readonly at?: Trail;
  readonly open: Completion;
  readonly missing?: true;
};

export type SourceSelection = AzaJsonSourcePath | { readonly root: AzaJsonSourcePath };

// Wrapper priority dominates alias priority. Only own data properties are source values, and
// numeric indices must not match identically spelled object keys or lose their completion.
export const selectSources = (
  bases: readonly Candidate[],
  paths: readonly SourceSelection[],
  target: Trail | undefined,
  cut: AzaJsonCut | undefined,
  mode: "first-present" | "all" = "all",
  root?: Candidate,
): Candidate[] => {
  const sources: Candidate[] = [];
  for (const base of bases) {
    for (const selection of paths) {
      const rooted = isRootSelection(selection);
      // Root alternatives belong to their declared priority, not to each repeated wrapper.
      if (rooted && base !== bases[0]) continue;
      const path = rooted ? selection.root : selection;
      let source: Candidate | undefined = rooted ? root : base;
      for (const step of path) {
        if (
          source === undefined ||
          (source.missing !== true && (typeof source.value !== "object" || source.value === null))
        ) {
          source = undefined;
          break;
        }
        if (source.missing !== true && Array.isArray(source.value) !== (typeof step === "number")) {
          source = undefined;
          break;
        }
        const cursor = descendCompletion(source.open, step, cut);
        const descriptor: PropertyDescriptor | undefined =
          source.missing === true ? undefined : Object.getOwnPropertyDescriptor(source.value, step);
        // Completion can name a withheld token with no own value. Carry only its path, never
        // fabricate undefined data or let it defeat a later present source alternative.
        if (
          descriptor === undefined ||
          !Object.hasOwn(descriptor, "value") ||
          isWithheld(cursor, cut)
        ) {
          if (cursor === undefined) {
            source = undefined;
            break;
          }
          source = {
            value: undefined,
            missing: true,
            at: { parent: source.at, step },
            open: cursor,
          };
          continue;
        }
        source = {
          value: descriptor.value,
          at:
            source.at === target?.parent && step === target?.step
              ? target
              : { parent: source.at, step },
          open: cursor,
        };
      }
      if (source !== undefined) {
        sources.push(source);
        // Value rules cannot use a lower-priority alias; merges still need every source.
        if (mode === "first-present" && source.missing !== true) return sources;
      }
    }
  }
  return sources;
};

const isRootSelection = (
  selection: SourceSelection,
): selection is { readonly root: AzaJsonSourcePath } => !Array.isArray(selection);
