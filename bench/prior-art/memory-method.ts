// SPDX-License-Identifier: Apache-2.0

export const MEMORY_CALLS = 400;
export const MEMORY_SAMPLE_INTERVAL = 10;

// Sample after the first parse, then at equal intervals and at the final
// delivery. Send batches to native hosts so they cannot shift the cadence.
export function memoryBatches() {
  const batches = [1];
  for (let done = 1; done < MEMORY_CALLS; done += MEMORY_SAMPLE_INTERVAL)
    batches.push(Math.min(MEMORY_SAMPLE_INTERVAL, MEMORY_CALLS - done));
  return batches;
}
