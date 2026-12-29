// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonShapeSummary } from "./shape-accumulator";
import type { DamageSum } from "./shape-trie";
import { addDamage, foldShape, shapeTrie } from "./shape-trie";

/**
 * A new summary of every input summary, inputs untouched: a caller summarising shards, files or a
 * stream it reads in pieces gets what one call over everything would give, counts, ranges,
 * completeness and damage included (repairs add up, `confidence` keeps the lowest). `maxPaths`
 * bounds the result as `shape` bounds a pass (default unbounded: the inputs were bounded already).
 * The walk itself is `foldShape`, which `shape` needs to commit each root; this export only names
 * the job, so its own import stays cheap.
 */
export const mergeShapes = (
  summaries: readonly AzaJsonShapeSummary[],
  options?: { readonly maxPaths?: number | null } | null,
): AzaJsonShapeSummary => {
  const max = options?.maxPaths == null ? Infinity : Math.max(1, Math.floor(options.maxPaths));
  const trie = shapeTrie(max);
  let complete = true;
  let damage: DamageSum | undefined;
  for (const summary of summaries) {
    foldShape(trie, summary.shape, summary.omitted);
    complete &&= summary.complete;
    if (summary.damage !== undefined) damage = addDamage(damage, summary.damage);
  }
  return {
    shape: trie.root,
    values: trie.root.count,
    omitted: trie.omitted,
    complete,
    ...(damage && { damage }),
  };
};
