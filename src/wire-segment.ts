// SPDX-License-Identifier: Apache-2.0

import { indexRange } from "./index-range";
import { keyMatch, valueMatch } from "./text-match";
import type { AzaJsonIndexRange } from "./index-range";
import type { AzaJsonKeyMatch, AzaJsonValueMatch } from "./text-match";

type Made = AzaJsonIndexRange | AzaJsonKeyMatch | AzaJsonValueMatch;

/**
 * Rebuilds a segment from its `toJSON` spelling in a worker's message, through the factory that made
 * it. Only the worker entry imports this, so no app that selects ships a factory it never named.
 */
export const segmentFromWire = (segment: ReturnType<Made["toJSON"]>): Made =>
  "value" in segment
    ? valueMatch(segment.value)
    : "from" in segment
      ? indexRange(segment)
      : keyMatch(segment);
