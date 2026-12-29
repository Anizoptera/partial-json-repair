// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonStreamParserOptions } from "./options";
import { automaticPreview } from "./preview";
import { sharedView } from "./snapshot-shared";
import { streamPacing } from "./stream-pacing";

// Coalesce expensive consumer/serialization work without withholding first progress or roots.
// Loopback measurements support fewer full snapshots, not a WAN-optimal cadence; keep it tunable.
const networkPreview = () => {
  // One pure call boundary keeps imported setup removable even without package metadata.
  const pacing = streamPacing({ publicationMilliseconds: 32 });
  // Network consumers receive source content plus completion; UI markers remain an explicit choice.
  return Object.freeze({
    view: sharedView,
    preview: automaticPreview,
    pacing,
  } as const) satisfies AzaJsonStreamParserOptions;
};

export const NETWORK_PREVIEW = /* @__PURE__ */ networkPreview();
