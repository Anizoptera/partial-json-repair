// SPDX-License-Identifier: Apache-2.0

// Minifiers preserve these feature-owned literals or properties; consumers control both presence and absence.
export const FEATURE_MARKERS = {
  normalization: "conversion-failed",
  "nested JSON": "decodeJson:",
  "transfer encoding": "The update could not be encoded.",
  "transfer bytes": "Transfer body handling and cleanup failed.",
  "transfer receipt": "The transfer ended before its terminal frame.",
  metrics: "dangerousKeysBlocked",
  // Empty reports are optional too; this field catches their retention without a full assembler.
  "report projection": "entriesComplete",
  // Totals and confidence belong to diagnostics even when no report assembler survives.
  "report tally": "certainty",
  "repair report entries": ".repairs.push(",
  "text edit recording": ".edits.push(",
  transport: "source-failed",
  "stream position history": ".runs.slice(",
  // Match the object method definition, not the optional delegate's `.retain(` call.
  "fragment position pins": ",retain(",
  // A method name: the minifier renames locals, never property names, and only `Snapshotter` has it.
  views: "selectedState",
  "stream previews": 'kind:"flush"',
  "live views": "pendingText",
  "view readers": "pendingMatch",
  "view frame readers": "builtDepth",
  // Only decoded delivery owns this counter; shared failure tags are not codec evidence.
  "scalar fragments": "nextFragment",
  // A reader's optional call retains emission code even when no Picks implementation is imported.
  "fragment emission": ".fragmentData(",
  "source fragment delivery": "delivered scalar source",
  "fragment setup guidance": "takes imported `decodedFragments` for recovered content",
  stringify: "non-plain-object",
  // U+2069, the last isolate the filter removes, as the minifier spells it: only `safe-text` holds it.
  "safe text": "8297",
  // keyMatch/valueMatch: exact-key selection must not ship text matching (HLD D5).
  "text matching": "an exact key is the plain string segment",
  // indexRange: selecting by exact key or index must not ship ranges (HLD D5).
  "index ranges": "with non-negative integers",
  // A property name every summary writes: shape and mergeShapes only (HLD D5).
  "shape summaries": "stringLength",
  // shapeToJsonSchema's type order: only schema export holds it.
  "shape schema export": '"boolean","null"',
  repair: "repair edit run is incomplete",
  "span projection": "one-shot span projection yielded",
  // Single-root projection does not consume individual selected deliveries.
  "multi-value delivery": "consumeDelivery",
  // Schema capabilities, each its own import: reading the schema, the repairs `project` applies, the partial view.
  "schema reading": "loop that reads no input",
  "schema repairs": "keyTypo",
  "schema partials": '"absent"',
} as const;
