// SPDX-License-Identifier: Apache-2.0
/**
 * The Python runner's pins and run label, apart from `baseline.ts` (which builds the package when
 * imported) so the label's readers, `versionOf`'s test among them, import the one spelling the
 * runner is checked against, as `NATIVE_LABEL` does for the native runner.
 */
export const PYTHON = "3.14";
export const JSON_REPAIR_PY = "0.64.10";
/** `hostOf` reads this as release `3.14` and pin `json_repair`. */
export const PYTHON_LABEL = `python ${PYTHON} json_repair ${JSON_REPAIR_PY}`;
