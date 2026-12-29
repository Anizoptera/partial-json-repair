// Times the engine JSON parsers on the SAME bytes `rust/bench` measures.
//
// Scoping a comparison to Rust crates measures the crate ecosystem, not the state of the art.
// `JSON.parse` in JavaScriptCore and V8 is heavily optimised C++ with far more engineering behind it
// than any crate, so it is the closest available thing to a practical ceiling for reading JSON into
// a language-native tree — and it is this package's real competition on clean input, because the
// TypeScript half delegates straight to it. If an engine beats the Rust scanner on clean input, the
// Rust port's clean path is not earning its crossing, and that is a fact about the architecture
// rather than about micro-optimisation.
//
// The documents come from `rust/bench/… dump:<dir>` rather than from a generator here: a second
// generator would compare generators as much as parsers, and the difference would be invisible
// because both would emit plausible JSON.
//
// Run it under BOTH runtimes on the same file — node 24 executes TypeScript directly, so neither
// gets a transpile step the other does not pay:
//
//   bun run build && bun scripts/rust/cargo.ts run --release --manifest-path rust/bench/Cargo.toml -- dump:/tmp/ladder
//   for i in 1 2 3 4 5; do bun  rust/js-adapters/bench/engine-ladder.ts /tmp/ladder; done
//   for i in 1 2 3 4 5; do node rust/js-adapters/bench/engine-ladder.ts /tmp/ladder; done
//
// Timing goes through `bench/estimator.ts`, the one estimator every bench uses: the minimum within
// a process, the error bar from separate PROCESSES (the loops above), warm-up floored in invocations.

import { readdirSync, readFileSync } from "node:fs";
import { estimate } from "../../../bench/estimator.ts";

const directory = process.argv[2] ?? "/tmp/ladder";
// `Bun` is a global only under bun, so its absence is what names the runtime. The tag goes into
// every row because a number without the engine that produced it cannot be compared to anything.
const bun = (globalThis as { Bun?: { version: string } }).Bun;
const runtime = bun === undefined ? `node-${process.versions.node}` : `bun-${bun.version}`;

// A sink the engine cannot prove unused, so the parse cannot be optimised away.
let sink = 0;
const parseText = (text: string): void => {
  sink += typeof JSON.parse(text) === "object" ? 1 : 0;
};
const decoder = new TextDecoder();
const parseBytes = (bytes: Uint8Array): void => {
  sink += typeof JSON.parse(decoder.decode(bytes)) === "object" ? 1 : 0;
};

for (const file of readdirSync(directory).toSorted()) {
  if (!file.endsWith(".json")) continue;
  const name = file.replace(/\.json$/u, "").replace("-", "/");
  const text = readFileSync(`${directory}/${file}`, "utf8");
  const bytes = new Uint8Array(readFileSync(`${directory}/${file}`));

  // Two rows, because they answer different questions. A consumer holding a decoded string pays
  // only the parse; one holding bytes off a socket or a file pays the decode too, which is the
  // comparison the Rust subjects make, since they take `&[u8]`.
  const rows: [string, number][] = [
    [`${runtime}/JSON.parse`, estimate(() => parseText(text))],
    [`${runtime}/decode+parse`, estimate(() => parseBytes(bytes))],
  ];
  for (const [subject, ns] of rows) {
    process.stdout.write(
      `${JSON.stringify({ case: name, bytes: bytes.length, subject, ns, ok: true })}\n`,
    );
  }
}
// Reading the sink keeps every parse above observable; the branch is never taken.
if (sink === -1) process.exit(9);
