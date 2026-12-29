// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonStreamParserOptions } from "./options";
import { sharedView } from "./snapshot-shared";
import { automaticPreview } from "./preview";

// Reuse finished branches between frames; mark only the copied string prefix, never parser-owned content.
export const STREAMING_PREVIEW = /* @__PURE__ */ Object.freeze({
  view: sharedView,
  preview: automaticPreview,
  cutSuffix: true,
} as const) satisfies AzaJsonStreamParserOptions;
