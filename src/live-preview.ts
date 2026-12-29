// SPDX-License-Identifier: Apache-2.0

import { createPreview, createPublication } from "./preview";
import { liveView } from "./snapshot-live";
import type { AzaJsonPreviewFeature } from "./types";

// No copying or freezing of the value tree; the live tag keeps these updates distinct from snapshots.
const createLivePreview = () =>
  Object.freeze({
    view: liveView,
    preview: Object.freeze({
      feature: "preview" as const,
      view: liveView,
      create: createPreview,
      schedule: createPublication,
    }),
  });
// Expose the feature contract, keeping the private publisher out of consumer declarations.
export const LIVE_PREVIEW: Readonly<{
  view: typeof liveView;
  preview: AzaJsonPreviewFeature<typeof liveView>;
}> = /* @__PURE__ */ createLivePreview();
