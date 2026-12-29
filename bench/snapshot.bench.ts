// SPDX-License-Identifier: Apache-2.0

/**
 * What a shared view costs per call, which is what decided that the live tree is never exposed.
 *
 * `view: sharedView` copies the spine from root to the incomplete node — O(depth + width of the open
 * containers), not O(size), because every finished branch is shared. A live view would hand back the parser's own
 * object for O(1), and would mutate under the reader. Shipping that footgun is permanent; the only
 * thing that could earn it is a cost a caller cannot absorb, and this number says there is none.
 *
 * Each `bench` runs an entire stream — every chunk fed, a snapshot taken after each — because a
 * streaming UI pulls a view once per chunk and a single call in isolation would measure a cold
 * spine. **But read the result per CALL, dividing by `CHUNKS`.** A per-stream figure is the
 * per-call cost multiplied by a chunk count that is a constant in this file rather than a fact about
 * any caller, so any budget written in per-stream terms can be crossed or not crossed by editing the
 * line below — which is exactly what happened to the 4 ms threshold this bench was written against.
 *
 * Depth is chosen by the INPUT, not by us, which is why this sweeps rather than samples: the answer
 * has to hold at the deepest nesting the default budget permits, not at a depth we picked.
 *
 * Never gates. It informs one decision and is then evidence for it.
 */
import { bench, describe, run } from "./harness.ts";

import { createStreamParser } from "../src/parser";
import { ownedView, sharedView } from "../src/index";
import { deepSnapshot, openSnapshot } from "./snapshot-source";

/** How many chunks a stream is cut into — one view per chunk, as a UI would. */
const CHUNKS = 1000;

/**
 * Nesting `depth` deep with a payload at the bottom, so the spine copy has something to walk and the
 * shared branches have something to be. Left unclosed on purpose: an incomplete value is the only
 * state in which a snapshot is interesting, and it is the state a stream is in at every chunk but
 * the last.
 */
const deepText = (depth: number): string => {
  const rows = Array.from({ length: 30 }, (_, i) => `"k${i}":${i},"s${i}":"v${i}"`).join(",");
  return `${'{"a":'.repeat(depth)}{${rows}`;
};

/**
 * `snapshot: false` is the CONTROL, and it is what makes this measure anything.
 *
 * Deeper input is also longer input — 512 levels carry 2.6 KB of `{"a":` that 4 levels do not — so
 * the difference between two depths is part scan and part snapshot, and comparing depths alone
 * cannot say which. Each depth is therefore run twice, identically but for the snapshot call, and
 * the snapshot's true cost is the difference between the pair. Reading the with-snapshot number
 * alone would have attributed the scan of a 5x longer document to the view.
 */
const stream = (name: string, text: string, snapshot: boolean) => {
  const size = Math.ceil(text.length / CHUNKS);
  const chunks = Array.from({ length: CHUNKS }, (_, i) => text.slice(i * size, (i + 1) * size));
  const maxDepth = 600;
  const read = (capture?: unknown[]) => {
    const sp = createStreamParser({ maxDepth, view: sharedView });
    for (const chunk of chunks) {
      const feed: unknown[] | undefined = capture ? [] : undefined;
      for (const item of sp.feed(chunk)) feed?.push(item);
      // The input stays open. Snapshot after every feed, even when timing discards it.
      const view = snapshot ? sp.snapshot() : undefined;
      capture?.push(snapshot ? [feed, view] : [feed]);
    }
  };
  bench(
    name,
    () => {
      read();
    },
    () => {
      const actual: unknown[] = [];
      read(actual);
      const expected = chunks.map((_, i) =>
        snapshot ? [[], deepSnapshot(text.slice(0, (i + 1) * size))] : [[]],
      );
      return {
        input: chunks,
        settings: { maxDepth, view: "shared", snapshot },
        expected,
        actual,
      };
    },
  );
};

/**
 * Three depths x with/without the snapshot. 512 is the default budget's ceiling, so it is the worst
 * case a caller reaches without raising it; the other two make the result a slope rather than a
 * single number, which is what shows whether cost tracks DEPTH (as the design claims) or SIZE (which
 * would mean the branch sharing is not working).
 */
/**
 * Width is the other axis, and the one the depth sweep cannot see: every open container is copied
 * shallowly, so a snapshot of an array still being filled costs its width. One space is fed before
 * each pull because a pull with nothing new returns the memoised snapshot and would measure nothing.
 */
const wide = (width: number, view: "shared" | "owned") => {
  const settings = { maxBuffer: 1 << 26, maxRetained: 1 << 26 };
  const create = () =>
    createStreamParser({
      view: view === "owned" ? ownedView : sharedView,
      ...settings,
    });
  const sp = create();
  const values = Array.from({ length: width }, (_v, i) => i);
  const prefix = `[${values.join(",")},`;
  const advance = " ";
  const pull = (parser: typeof sp, feed?: unknown[]) => {
    for (const item of parser.feed(advance)) feed?.push(item);
    return parser.snapshot();
  };
  for (const _ of sp.feed(prefix)) {
    /* drain */
  }
  bench(
    `width ${width}: ${view}`,
    () => {
      pull(sp);
    },
    () => {
      const parser = create();
      const first = [...parser.feed(prefix)];
      const feed: unknown[] = [];
      const snapshot = pull(parser, feed);
      return {
        input: [prefix, advance],
        settings: { ...settings, view },
        expected: [[], [], openSnapshot(values, [], "between")],
        actual: [first, feed, snapshot],
      };
    },
  );
};

describe("one snapshot of an open root array, by width", () => {
  for (const width of [1_000, 10_000, 100_000]) {
    wide(width, "shared");
    wide(width, "owned");
  }
});

describe(`a shared view over a ${CHUNKS}-chunk stream`, () => {
  for (const depth of [512, 64, 4]) {
    const text = deepText(depth);
    stream(`depth ${depth}: feed + snapshot`, text, true);
    stream(`depth ${depth}: feed only (control)`, text, false);
  }
});

await run();
