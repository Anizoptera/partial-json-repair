// SPDX-License-Identifier: Apache-2.0
/** Chunk sizes in UTF-16 units: a token-sized delta, a small network read, a large one. */
export const CHUNK_SIZES = [16, 256, 4096] as const;
/** At most one read per chunk, capped at one second of a 60 Hz renderer. */
export const FRAMES = 60;

/** Rows of the shared clean payload per document; the largest repeats the payload. */
export const SIZES = [
  { label: "4k", rows: 48 },
  { label: "34k", rows: 400 },
  { label: "1m", rows: 12_000 },
] as const;

/**
 * The job name of one stream session at one chunk size: the key every stream reader's rate is
 * stored under. Built only here; the sessions `stream.ts` emits carry it to the other runners
 * (Rust reads `plans[].job`), so no runner re-spells it and a rename cannot split one job in two.
 */
export const streamJob = (label: string, chunk: number): string => `stream-${label}-c${chunk}`;

// Keep the planned cells even when a session never reaches any runner.
const chunks = new Map(
  SIZES.flatMap(({ label }) =>
    CHUNK_SIZES.map((chunk) => [streamJob(label, chunk), chunk] as const),
  ),
);
export const STREAM_JOBS = [...chunks.keys()];

export function expectedFrames(job: string, bytes: number) {
  const chunk = chunks.get(job);
  return chunk && Math.min(FRAMES, Math.ceil(bytes / chunk));
}
