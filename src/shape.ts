// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonParserOptions } from "./options";
import { resolveOptions } from "./options";
import { shapeAccumulator } from "./shape-accumulator";
import type { AzaJsonShapeSummary } from "./shape-accumulator";
import type { AzaJsonInput } from "./types";
import { parseManyResolved } from "./whole-iteration";

/**
 * Every parse option applies as it does to `parseMany`, because the summary describes exactly what
 * `parseMany` delivers with them: `select` summarises the selected values, root filters the roots
 * they keep, key policy the members it leaves.
 */
export type AzaJsonShapeOptions = AzaJsonParserOptions & {
  /**
   * Distinct paths kept in the summary, so an agent reading it gets a bounded answer (default 256,
   * about a screen). Paths past it are counted in `omitted`; the pass reads the whole input anyway.
   */
  readonly maxPaths?: number | null;
};

/**
 * The shape of unknown JSON: the job an agent does today with `jq keys`, `type` and `length`, run
 * per level over a value built whole, answered in one call for damaged and streamed input too. It
 * folds each value `parseMany` delivers (a failure's recovered value included) and releases it, so
 * the answer can never disagree with what a parse returns (HLD: one root held at a time).
 */
export const shape = (
  input: AzaJsonInput,
  options?: AzaJsonShapeOptions | null,
): AzaJsonShapeSummary => {
  const { maxPaths, ...parse } = options ?? {};
  const summary = shapeAccumulator({ maxPaths });
  for (const outcome of parseManyResolved(resolveOptions(parse), input)) summary.add(outcome);
  return summary.summary();
};
