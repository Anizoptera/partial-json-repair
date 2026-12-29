// SPDX-License-Identifier: Apache-2.0

/**
 * The streaming workload: one document arriving in chunks while a renderer reads the value being
 * built once per frame, for this package and every streaming rival, each through its OWN API.
 *
 *     bun bench/prior-art/stream.ts            # human-readable correctness and rates
 *     EMIT=json bun bench/prior-art/stream.ts  # the runner protocol `baseline.ts` reads
 *
 * A runner in the `baseline.ts` matrix, not a report of its own: it prints the same {@link Emitted}
 * shape, so the forks, the ratio against this runtime's `JSON.parse` and the rounding are shared.
 *
 * **Pull-per-frame, with the frame count fixed per document.** A renderer reads at its display
 * rate, not once per network chunk, so the frame count is independent of the chunk size: chunk size
 * then prices feeding, and the frames price reading. A rival with no incremental state (the
 * re-parse family: the OpenAI and Anthropic vendored parsers, the AI SDK, `partial-json`) pays one
 * full parse of the buffer per frame, which is exactly what its users pay; a rival with no partial
 * view at all (`@streamparser/json` delivers only finished values at the root) reads nothing per
 * frame, and its cell prices feeding alone.
 *
 * **Correctness first.** Every session's final value is compared with the one-shot oracle by a
 * strict structural walk — not a serialiser, which drops `undefined` and prints `NaN` as `null`,
 * the very differences a wrong answer would show. A subject whose final value differs gets no rate
 * for that cell. An untimed pass observes each live value before the next feed can mutate it.
 */

import { Buffer } from "node:buffer";
import { readFileSync } from "node:fs";

import { JSONParser } from "@streamparser/json";
import { partialParse as anthropicPartialParse } from "@anthropic-ai/sdk/_vendor/partial-json-parser/parser";
import { parsePartialJson as aiParsePartialJson } from "ai";
import { parse as jsonriverParse } from "jsonriver";
import { partialParse as openaiPartialParse } from "openai/_vendor/partial-json-parser/parser";
import { ALL, parse as partialJsonParse } from "partial-json";

// Keep the emitted-JS extension for Deno's direct module loader.
import { createStreamParser, parse as ours, sharedView } from "../../dist/index.js";
import { estimate, estimateAsync } from "../estimator.ts";
import {
  type Emitted,
  type Observation,
  jobsOf,
  readerOf,
  referenceOf,
  REFERENCE_CASE,
  rateOfSample,
} from "./inspection-scope.ts";
import { sameValue, seenDifference, seenError } from "./same-value.ts";
import { CHUNK_SIZES, FRAMES, SIZES, streamJob } from "./stream-schedule.ts";
import { frameTargets, observeFrames } from "./stream-frames.ts";

/** One streaming session's input: the chunks and, per chunk, whether a frame reads after it. */
type Session = {
  readonly chunks: readonly string[];
  readonly frameAfter: readonly boolean[];
  read: (at: number, value: unknown) => void;
};

const session = (text: string, chunk: number): Session => {
  const chunks: string[] = [];
  for (let i = 0; i < text.length; i += chunk) chunks.push(text.slice(i, i + chunk));
  const n = chunks.length;
  // Frame f falls after the chunk where the cumulative share of FRAMES first passes f; with fewer
  // chunks than frames every chunk ends a frame.
  const frameAfter = chunks.map(
    (_, i) => Math.floor(((i + 1) * FRAMES) / n) > Math.floor((i * FRAMES) / n),
  );
  return { chunks, frameAfter, read: touch };
};

/** Defeats dead-code elimination of a frame read without costing a traversal. */
let sink = 0;
const touch = (_at: number, v: unknown): void => {
  if (v !== undefined) sink++;
};

/** A subject returns the final value of one whole session, or throws. */
type Subject = {
  readonly name: string;
  readonly run: (s: Session) => unknown;
  readonly async?: false;
};
type AsyncSubject = {
  readonly name: string;
  readonly run: (s: Session) => Promise<unknown>;
  readonly async: true;
};

/** Re-parse family: accumulate text, run the whole-buffer parser per frame and once at the end. */
const reparse = (name: string, fn: (text: string) => unknown): Subject => ({
  name,
  run: ({ chunks, frameAfter, read }) => {
    let text = "";
    for (let i = 0; i < chunks.length; i++) {
      text += chunks[i];
      if (frameAfter[i]) read(i, fn(text));
    }
    return fn(text);
  },
});

const SUBJECTS: readonly (Subject | AsyncSubject)[] = [
  {
    name: "partial-json-repair",
    run: ({ chunks, frameAfter, read }) => {
      const stream = createStreamParser({ view: sharedView });
      let final: unknown;
      for (let i = 0; i < chunks.length; i++) {
        for (const r of stream.feed(chunks[i] ?? "")) {
          if (!r.ok) throw new Error(r.failure.kind);
          final = r.value;
        }
        if (frameAfter[i]) {
          const snap = stream.snapshot();
          if (!snap.ok) throw new Error(snap.failure.kind);
          read(i, snap.value?.value ?? final);
        }
      }
      for (const r of stream.end()) {
        if (!r.ok) throw new Error(r.failure.kind);
        final = r.value;
      }
      return final;
    },
  },
  {
    // Its only API is an async iterator over an async chunk source; each yield is the value so far,
    // mutated in place, so the frame read is the latest yield.
    name: "jsonriver",
    async: true,
    run: async ({ chunks, frameAfter, read: observe }) => {
      let pulled = 0;
      let latest: unknown;
      let read = 0;
      // A late yield cannot supply a past frame. Sample the live value before
      // releasing the next chunk, including the pull that discovers EOF.
      const sample = () => {
        if (read < pulled && frameAfter[pulled - 1]) observe(pulled - 1, latest);
        read = pulled;
      };
      // A plain async iterable rather than an async generator, so the source adds no awaits of its
      // own: the hops measured are the ones jsonriver itself requires.
      const source: AsyncIterable<string> = {
        [Symbol.asyncIterator]: () => ({
          next: () => {
            sample();
            const c = chunks[pulled];
            if (c === undefined) return Promise.resolve({ done: true, value: undefined });
            pulled++;
            return Promise.resolve({ done: false, value: c });
          },
        }),
      };
      for await (const v of jsonriverParse(source)) latest = v;
      sample();
      return latest;
    },
  },
  {
    // Delivers finished values only; with `paths: ["$"]` that is the root, once. No partial root.
    name: "@streamparser/json",
    run: ({ chunks }) => {
      const parser = new JSONParser({ paths: ["$"] });
      let final: unknown;
      parser.onValue = ({ value }) => {
        final = value;
      };
      for (const chunk of chunks) parser.write(chunk);
      // With no `separator` it ends itself after the first document, and `end()` on an ended
      // parser throws; calling it only on an open parser keeps a truncated stream an error.
      if (!parser.isEnded) parser.end();
      return final;
    },
  },
  {
    name: "ai parsePartialJson",
    async: true,
    run: async ({ chunks, frameAfter, read }) => {
      let text = "";
      for (let i = 0; i < chunks.length; i++) {
        text += chunks[i];
        // Sequential by nature: each frame parses the buffer as it stood at that frame.
        // oxlint-disable-next-line eslint/no-await-in-loop
        if (frameAfter[i]) read(i, (await aiParsePartialJson(text)).value);
      }
      const done = await aiParsePartialJson(text);
      if (done.state === "failed-parse") throw new Error("failed-parse");
      return done.value;
    },
  },
  reparse("openai partialParse", (t) => openaiPartialParse(t) as unknown),
  reparse("anthropic partialParse", (t) => anthropicPartialParse(t)),
  reparse("partial-json", (t) => partialJsonParse(t, ALL)),
];

type Doc = { readonly label: string; readonly text: string; readonly want: readonly unknown[] };

/** The documents, built from the shared clean case so the rows keep one owner. */
const documents = (clean: string): Doc[] => {
  const payload = JSON.parse(clean) as unknown[];
  return SIZES.map(({ label, rows }) => {
    const value = Array.from({ length: rows }, (_, i) => payload[i % payload.length]);
    const text = JSON.stringify(value);
    if (Buffer.byteLength(text) !== text.length)
      throw new Error("Stream jobs require identical byte and UTF-16 boundaries");
    return { label, text, want: value };
  });
};

const attempt = async (subject: Subject | AsyncSubject, s: Session): Promise<unknown> => {
  try {
    return { ok: true, value: subject.async ? await subject.run(s) : subject.run(s) };
  } catch (error) {
    return { ok: false, error };
  }
};

const runtime = (): string => {
  const deno = (globalThis as { Deno?: { version: { deno: string } } }).Deno;
  const bun = (globalThis as { Bun?: { version: string } }).Bun;
  return deno
    ? `deno ${deno.version.deno}`
    : bun
      ? `bun ${bun.version}`
      : `node ${process.versions.node}`;
};

/** The case documents arrive on stdin from `baseline.ts`, or are read from `compare.ts`'s owner. */
const cleanCase = (): string => {
  const input = readFileSync(0, "utf8");
  const cases = JSON.parse(input) as Record<string, unknown>;
  const text = cases[REFERENCE_CASE];
  if (typeof text !== "string") throw new TypeError("stdin lacks reference " + REFERENCE_CASE);
  return text;
};

const main = async (): Promise<void> => {
  const clean = cleanCase();
  const docs = documents(clean);
  const sessions = docs.map(({ label, text, want }) => ({
    label,
    text,
    want,
    plans: CHUNK_SIZES.map((chunk) => {
      const feed = session(text, chunk);
      const frames = feed.frameAfter.flatMap((read, i) => (read ? [i] : []));
      return {
        chunk,
        job: streamJob(label, chunk),
        feed,
        frames: frameTargets(want, frames, chunk),
      };
    }),
  }));
  // Ship the same frame boundaries to byte readers. These fixtures are ASCII,
  // so chunk offsets also identify the exact same UTF-16 prefixes.
  if (process.env["EMIT"] === "sessions") {
    console.log(
      JSON.stringify(
        sessions.map(({ label, text, plans }) => ({
          label,
          text,
          plans: plans.map(({ chunk, job, frames }) => ({ chunk, job, frames })),
        })),
      ),
    );
    return;
  }
  // The oracle is checked against this package's own one-shot parse once, so a document the
  // oracle and the package disagree on cannot silently become the reference.
  for (const d of docs) {
    const r = ours(d.text);
    if (!r.ok || !sameValue(r.value, d.want)) throw new Error(`oracle disagrees on ${d.label}`);
  }
  const rates: Record<string, Record<string, Observation>> = {
    [referenceOf("stream")]: {
      [REFERENCE_CASE]:
        Buffer.byteLength(clean) /
        1024 /
        1024 /
        (estimate(() => {
          JSON.parse(clean);
        }) /
          1e9),
    },
  };
  const rejected: string[] = [];
  for (const subject of SUBJECTS) {
    const cells: Record<string, Observation> = {};
    const reader = readerOf("stream " + runtime(), subject.name);
    if (!reader) throw new Error("Unregistered stream reader " + subject.name);
    for (const d of sessions)
      for (const { job: cell, feed: s, frames } of d.plans) {
        // The record owns which stream jobs this reader is owed, as in every other runner.
        if (!jobsOf(reader).includes(cell)) continue;
        const check = reader.delivery === "Frames" ? observeFrames(d.want, frames) : undefined;
        // Cells run one after another on purpose: concurrent timings would contend for the CPU.
        // oxlint-disable-next-line eslint/no-await-in-loop
        const got = (await attempt(subject, check ? { ...s, read: check.read } : s)) as {
          ok: boolean;
          value?: unknown;
          error?: unknown;
        };
        if (!got.ok || !sameValue(got.value, d.want)) {
          cells[cell] = got.ok
            ? { verdict: "answer differs", seen: seenDifference(d.want, got.value) }
            : { verdict: "call failed", seen: seenError(got.error) };
          rejected.push(
            `${subject.name} ${cell}: ${got.ok ? "final value differs from oracle" : String(got.error)}`,
          );
          continue;
        }
        if (check && !check.complete()) {
          cells[cell] = { verdict: "prefix differs", seen: check.seen() };
          rejected.push(subject.name + " " + cell + ": scheduled prefix differs, " + check.seen());
          continue;
        }
        const ns = subject.async
          ? // oxlint-disable-next-line eslint/no-await-in-loop
            await estimateAsync(() => subject.run(s))
          : estimate(() => {
              subject.run(s);
            });
        const rate = d.text.length / 1024 / 1024 / (ns / 1e9);
        cells[cell] = check ? { rate, frames: frames.length } : rate;
      }
    rates[subject.name] = cells;
  }
  if (process.env["EMIT"] === "json") {
    const emitted: Emitted = { runtime: runtime(), rates };
    console.log(JSON.stringify(emitted));
    return;
  }
  console.log(`${runtime()} · up to ${FRAMES} checked reads per document · sink ${sink}`);
  for (const [name, cells] of Object.entries(rates))
    for (const [cell, sample] of Object.entries(cells)) {
      const rate = rateOfSample(sample);
      if (typeof rate === "number")
        console.log(`${name}\t${cell}\t${rate.toFixed(1)} MB/s (single process, no error bar)`);
    }
  for (const line of rejected) console.log(`rejected ${line}`);
};

await main();
