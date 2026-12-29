// SPDX-License-Identifier: Apache-2.0

import { addDamage, foldValue, shapeTrie } from "./shape-trie";
import type { AzaJsonShape, DamageSum } from "./shape-trie";

/** What a shape summary found over every value added to it. */
export type AzaJsonShapeSummary = {
  /** One trie for all values: a JSONL file is summarised as one record shape. */
  readonly shape: AzaJsonShape;
  /** How many values were summarised. */
  readonly values: number;
  /**
   * Values not summarised because their path would have passed `maxPaths`, each counted with
   * everything inside it once; nothing is refused.
   */
  readonly omitted: number;
  /** Every value ended in the input; `false` when one was cut or recovery stopped. */
  readonly complete: boolean;
  /**
   * How much recovery the summarised values needed; present only when the outcomes carried a
   * report (the `diagnostics` option), so a caller can tell a summary of clean input from one of
   * repaired input without a second pass.
   */
  readonly damage?: AzaJsonShapeDamage;
};

export type AzaJsonShapeDamage = {
  /** Repairs and refusals over every summarised value. */
  readonly counts: { readonly repairs: number; readonly errors: number };
  /**
   * The lowest `confidence` of any summarised value. The minimum, not the product: a product decays
   * with the number of records, so a long file clean but for one record would read as garbled,
   * while the worst record is the one a caller retries or inspects.
   */
  readonly confidence: number;
};

type Report = {
  readonly counts: { readonly repairs: number; readonly errors: number };
  readonly confidence: number;
};

/**
 * The part of a parse outcome a summary reads. Structural, so an item of `parseMany`,
 * `parseManyAsync` or `parseStream` passes as it is; a stream preview has no `ok` and cannot be
 * passed, which is right, since a preview is revisable and would count a value twice.
 */
export type AzaJsonShapeOutcome =
  | {
      readonly ok: true;
      readonly value: unknown;
      readonly complete?: boolean | undefined;
      readonly diagnostics?: Report | undefined;
    }
  | {
      readonly ok: false;
      readonly failure: {
        readonly kind: string;
        readonly recovered?: { readonly value: unknown } | undefined;
      };
      readonly diagnostics?: Report | undefined;
    };

/** A summary values are added to as they arrive: one record of a stream at a time. */
export type AzaJsonShapeAccumulator = {
  /** Folds one outcome: its value, or a failure's recovered value; input with no JSON adds nothing. */
  add(outcome: AzaJsonShapeOutcome): void;
  /** The summary so far. Live: a later `add` changes it; `mergeShapes` makes an independent copy. */
  summary(): AzaJsonShapeSummary;
};

const DEFAULT_MAX_PATHS = 256;

/**
 * Job: summarise values that arrive over time (a log tailed in chunks, a reply streamed record by
 * record) without holding them: each added value folds into the trie and can be released. `shape`
 * is this accumulator fed by `parseMany`. Its own module, so a stream caller ships no whole-input
 * reader (HLD D5).
 *
 * `maxPaths` (default 256, about a screen) bounds the distinct paths kept; a value past it is
 * counted in `omitted`, never refused.
 */
export const shapeAccumulator = (
  options?: { readonly maxPaths?: number | null | undefined } | null,
): AzaJsonShapeAccumulator => {
  const maxPaths = options?.maxPaths;
  const trie = shapeTrie(maxPaths == null ? DEFAULT_MAX_PATHS : Math.max(1, Math.floor(maxPaths)));
  let complete = true;
  let damage: DamageSum | undefined;
  return {
    add(outcome) {
      let delivered = true;
      let value: unknown;
      if (outcome.ok) {
        value = outcome.value;
        if (outcome.complete === false) complete = false;
      } else {
        // Input holding no JSON cuts nothing and delivers nothing.
        if (outcome.failure.kind === "no-json-found") return;
        complete = false;
        const recovered = outcome.failure.recovered;
        if (recovered === undefined) delivered = false;
        else value = recovered.value;
      }
      // Only a summarised value's recovery counts: a refusal that delivered nothing is told by
      // `complete`, and its repairs describe no value in the summary.
      if (!delivered) return;
      if (outcome.diagnostics !== undefined) damage = addDamage(damage, outcome.diagnostics);
      foldValue(trie, value);
    },
    summary() {
      return {
        shape: trie.root,
        // Every value folds into the root once, so its count is the value count.
        values: trie.root.count,
        omitted: trie.omitted,
        complete,
        ...(damage && { damage }),
      };
    },
  };
};
