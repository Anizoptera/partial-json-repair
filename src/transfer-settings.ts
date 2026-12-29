// SPDX-License-Identifier: Apache-2.0

import { checkHelperOptions, resolveSignal } from "./configuration-error";
import type { AzaJsonTransferOptions } from "./transfer-types";
import type { AzaJsonStopSignal } from "./stop-signal";

// Validate before acquiring a producer or reader. Reuse the shared own-option reader so inherited
// settings cannot change what gets cancelled and misspelled settings never silently do nothing.
export const transferSignal = (
  options?: AzaJsonTransferOptions | null,
): AzaJsonStopSignal | undefined =>
  options == null
    ? undefined
    : resolveSignal(checkHelperOptions(options, ["signal"]).signal ?? undefined);
