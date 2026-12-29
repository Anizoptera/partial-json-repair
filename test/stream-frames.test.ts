// SPDX-License-Identifier: Apache-2.0
import { expect, it } from "vitest";
import { frameTargets, observeFrames } from "../bench/prior-art/stream-frames";

it("checks the live record before another feed can overwrite a missed or stale read", () => {
  const rows = [{ a: 12, b: ["xy"] }];
  const text = JSON.stringify(rows);
  const first = '[{"a":1'.length - 1;
  const second = '[{"a":12,"b":["x'.length - 1;
  const last = text.length - 1;
  const frames = frameTargets(rows, [first, second, last], 1);
  const check = () => observeFrames(rows, frames);
  const good = check();
  const record = {};
  const live = [record];
  good.read(first, live);
  Object.assign(record, { a: 12, b: ["x"] });
  good.read(second, live);
  good.read(last, rows);
  expect(good.complete()).toBe(true);
  for (const [at, value] of [
    [first, live],
    [second, [{}]],
    [second, live],
  ] as const) {
    const wrong = check();
    wrong.read(at, value);
    wrong.read(second, live);
    wrong.read(last, rows);
    expect(wrong.complete()).toBe(false);
  }
});
