// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonViewFeature } from "./types";
import { createView } from "./snapshot";
import { copySharedOpen, shareFinished } from "./snapshot-shared";

// Wide completed arrays can make native freezing expensive. Keep stable snapshots by copying the
// open path, but require read-only use of shared branches; this never exposes the live open tree.
export const unfrozenSharedView: AzaJsonViewFeature<"shared"> = /* @__PURE__ */ createView(
  "shared",
  copySharedOpen,
  shareFinished,
  false,
);
