// SPDX-License-Identifier: Apache-2.0

import { checkHelperOptions, configurationError } from "./configuration-error";
import type { AzaJsonStreamPacing } from "./types";

/** Capture independent host-work and consumer-publication settings for reusable stream options. */
export type AzaJsonStreamPacingOptions = {
  readonly workMilliseconds?: number | null;
  readonly publicationMilliseconds?: number | null;
};

export type RuntimePacing = AzaJsonStreamPacing & {
  readonly read: () => {
    readonly workMilliseconds: number | undefined;
    readonly publicationMilliseconds: number | undefined;
  };
};

// Validate once before input ownership. Shared immutable settings cannot change a running stream.
export const streamPacing = (
  requested?: AzaJsonStreamPacingOptions | null,
): AzaJsonStreamPacing => {
  const given = checkHelperOptions(requested ?? {}, [
    "workMilliseconds",
    "publicationMilliseconds",
  ]);
  const duration = (field: "workMilliseconds" | "publicationMilliseconds") => {
    const value = given[field];
    if (value == null) return undefined;
    if (
      typeof value === "number" &&
      Number.isFinite(value) &&
      (field === "workMilliseconds" ? value > 0 : value >= 0)
    )
      return value;
    throw configurationError(
      { kind: "invalid-options", field: `pacing.${field}`, reason: "pacing" },
      `must be a ${field === "workMilliseconds" ? "positive" : "nonnegative"} finite number of milliseconds; omit it for the default`,
    );
  };
  const settings = Object.freeze({
    workMilliseconds: duration("workMilliseconds"),
    publicationMilliseconds: duration("publicationMilliseconds"),
  });
  return Object.freeze({ feature: "pacing", read: () => settings } satisfies RuntimePacing);
};
