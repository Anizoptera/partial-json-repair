// SPDX-License-Identifier: Apache-2.0

/** Validate stream controls once, before any parser state or source is owned. */
import type { AzaJsonStreamParserOptions, ResolvedOptions } from "./options";
import { isParseOption, resolveOptions } from "./options";
import {
  configurationError,
  copyOwnOptions,
  isPlainObject,
  ownOption,
  resolveSignal,
} from "./configuration-error";
import type { RuntimeView, ViewAccess } from "./snapshot";
import type { AzaJsonSnapshotResult } from "./parser";
import { VIEW_MODES } from "./view-mode";
import type { AzaJsonConfigurationFailure } from "./types";
import type { AzaJsonStopSignal } from "./stop-signal";
import type { PreviewFeature } from "./preview";
import type { RuntimePacing } from "./stream-pacing";

/** Stream-only options are validated here; the parse options go through `resolveOptions`. */
function refuse(field: string, reason: AzaJsonConfigurationFailure["reason"]): never {
  throw configurationError({ kind: "invalid-options", field, reason });
}

// The imported view owns its public reading method; older snapshot features need no new hook.
export const exposeView = (
  view: unknown,
  read: () => AzaJsonSnapshotResult,
): ViewAccess | undefined => {
  if (view == null) return undefined;
  const expose = ownOption(view, "expose") as RuntimeView["expose"];
  return expose?.(read) ?? { snapshot: read };
};

/**
 * `signal` belongs to the drive, the rest to the stream. The same `O` the items are typed by:
 * `signal` is the only key removed, and it shapes nothing. Checked as an object first, or `null`
 * would pass as no options and a string as its characters.
 */
export const splitSignal = <O extends AzaJsonStreamParserOptions>(
  options: (O & { signal?: AzaJsonStopSignal }) | undefined,
): readonly [O | undefined, AzaJsonStopSignal | undefined] => {
  if (options === undefined) return [undefined, undefined];
  if (!isPlainObject(options)) refuse("options", "object");
  const streamOptions = copyOwnOptions(options);
  const signal = resolveSignal(streamOptions.signal);
  delete streamOptions.signal;
  return [streamOptions, signal];
};
/**
 * `resolved` is the parse options already validated by the configuration handle. Supplying
 * it skips their validation and keeps ONE code path for the stream-only half: a second branch per
 * entry point lets the two forms drift apart.
 *
 * The stream-only check stays here even so: a `fragments` selection may not be paired with a
 * `view`, and only the resolved options say whether the selection asks for fragments. A released
 * parser runs this too, without building a stream: a bad option is a bug at its call site, which
 * answering `parser-closed` would hide until the same call reaches an open parser.
 */
export const streamSettings = (
  requested: AzaJsonStreamParserOptions | undefined,
  resolved?: ResolvedOptions,
): {
  readonly opts: ResolvedOptions;
  readonly view: RuntimeView | undefined;
  readonly summary: boolean;
  readonly fragments: boolean;
  readonly preview: PreviewFeature | undefined;
  readonly pacing: ReturnType<RuntimePacing["read"]> | undefined;
} => {
  if (requested !== undefined && !isPlainObject(requested)) refuse("options", "object");
  const given = requested ?? {};
  const parseOptions = copyOwnOptions(given);
  const { view: requestedView, summary, preview, pacing: requestedPacing } = parseOptions;
  delete parseOptions.view;
  delete parseOptions.summary;
  delete parseOptions.preview;
  delete parseOptions.pacing;
  if (
    requestedPacing != null &&
    (!isPlainObject(requestedPacing) ||
      ownOption(requestedPacing, "feature") !== "pacing" ||
      typeof ownOption(requestedPacing, "read") !== "function")
  )
    throw configurationError(
      { kind: "invalid-options", field: "pacing", reason: "import-required" },
      'takes imported `streamPacing(settings)` from "partial-json-repair"',
    );
  const pacing = (requestedPacing as RuntimePacing | null | undefined)?.read();
  // A parse option here is a caller who thinks this stream can still change how parsing works.
  // Ignoring it would silently drop what they asked for, so name it and where it belongs. Any other
  // key is a misspelling or belongs to another call, and saying "set it in `initParser`" would send
  // the caller to a second refusal.
  if (resolved !== undefined) {
    const stray = Object.keys(parseOptions)[0];
    if (stray !== undefined)
      refuse(stray, isParseOption(stray) ? "parse-option-on-stream" : "unknown");
  }
  if (
    preview !== undefined &&
    preview !== false &&
    (!isPlainObject(preview) ||
      ownOption(preview, "feature") !== "preview" ||
      typeof ownOption(preview, "create") !== "function" ||
      typeof ownOption(preview, "schedule") !== "function")
  )
    throw configurationError(
      { kind: "invalid-options", field: "preview", reason: "import-required" },
      'takes the imported `STREAMING_PREVIEW.preview`; pass `{ ...STREAMING_PREVIEW }` from "partial-json-repair"',
    );
  const view =
    requestedView ??
    (preview === undefined || preview === false ? undefined : ownOption(preview, "view"));
  if (view !== undefined) {
    if (typeof view !== "object" || view === null) refuse("view", "view");
    const mode = ownOption(view, "mode");
    if (
      ownOption(view, "feature") !== "view" ||
      !VIEW_MODES.some((candidate) => candidate === mode) ||
      typeof ownOption(view, "open") !== "function" ||
      (mode === "live" && typeof ownOption(view, "expose") !== "function")
    )
      refuse("view", "view");
  }
  if (preview !== undefined && preview !== false && view === undefined) {
    throw configurationError(
      { kind: "invalid-options", field: "preview", reason: "import-required" },
      'takes `STREAMING_PREVIEW.preview` together with a view; pass `{ ...STREAMING_PREVIEW }` from "partial-json-repair"',
    );
  }
  if (summary !== undefined && typeof summary !== "boolean") refuse("summary", "boolean");
  const opts = resolved ?? resolveOptions(parseOptions, undefined, undefined, true);
  if (opts.fragments && view !== undefined) refuse("view", "fragments-view");
  return {
    opts,
    pacing,
    view: view as RuntimeView | undefined,
    summary: summary ?? false,
    fragments: opts.fragments,
    preview: preview === false ? undefined : (preview as PreviewFeature | undefined),
  };
};
