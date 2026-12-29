// SPDX-License-Identifier: Apache-2.0

// Public async verbs already delegate to their imported execution value. Replace that engine
// constructor only; reusing the verbs preserves planning, configured overrides and signal joining.
import { engine } from "./test-entry";
import { createEngineWholeOperation } from "../../rust/js-adapters/src/engine-async";
import { executeCooperatively } from "../../src/cooperative-executor";
import type { SameThreadStrategy } from "../../src/same-thread-strategy";

export {
  parseAsync,
  parseManyAsync,
  repairAsync,
  findJsonSpanAsync,
  initAsyncParser,
} from "../../src/async";

const createOperation = createEngineWholeOperation(engine);
const start: SameThreadStrategy["start"] = (operation, input, planned, release) =>
  executeCooperatively(
    createOperation,
    operation,
    input,
    planned.options,
    planned.execution,
    planned.signal,
    undefined,
    release,
  );

// No worker export until that route reaches the forced engine; TS recovery is never a fallback.
export const auto = Object.freeze({
  feature: "execution",
  kind: "auto",
  start,
} satisfies SameThreadStrategy);
export const cooperative = Object.freeze({
  feature: "execution",
  kind: "cooperative",
  start,
} satisfies SameThreadStrategy);
