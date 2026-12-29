// SPDX-License-Identifier: Apache-2.0

export type TransferTextEdit = readonly [start: number, deleteCount: number, insert: string];
type Range = readonly [oldStart: number, oldEnd: number, newStart: number, newEnd: number];

// Meet forward and backward shortest-edit frontiers instead of retaining a frontier per edit.
// Coordinates count UTF-16 units: changing a surrogate half must not change the other half.
const bisect = function* (
  before: string,
  after: string,
  range: Range,
): IterableIterator<undefined, readonly [number, number] | undefined> {
  const [a, endA, b, endB] = range;
  const n = endA - a;
  const m = endB - b;
  const depth = Math.ceil((n + m) / 2);
  const offset = depth + 1;
  const forward = new Float64Array(depth * 2 + 3).fill(-1);
  const backward = new Float64Array(depth * 2 + 3).fill(-1);
  forward[offset + 1] = 0;
  backward[offset + 1] = 0;
  const delta = n - m;
  const odd = delta % 2 !== 0;
  // Bound comparison work between resumable checkpoints, including long matching snakes.
  let work = 0;
  for (let d = 0; d <= depth; d++) {
    for (let k = -d; k <= d; k += 2) {
      if (++work === 512) {
        work = 0;
        yield;
      }
      const index = offset + k;
      const left = forward[index - 1] ?? -1;
      const right = forward[index + 1] ?? -1;
      let x = k === -d || (k !== d && left < right) ? right : left + 1;
      let y = x - k;
      while (x < n && y < m && before.charCodeAt(a + x) === after.charCodeAt(b + y)) {
        x++;
        y++;
        if (++work === 512) {
          work = 0;
          yield;
        }
      }
      forward[index] = x;
      const reverseK = delta - k;
      if (odd && reverseK >= 1 - d && reverseK <= d - 1) {
        const reverse = backward[offset + reverseK] ?? -1;
        if (reverse >= 0 && x >= n - reverse) return [a + x, b + y];
      }
    }
    for (let k = -d; k <= d; k += 2) {
      if (++work === 512) {
        work = 0;
        yield;
      }
      const index = offset + k;
      const left = backward[index - 1] ?? -1;
      const right = backward[index + 1] ?? -1;
      let x = k === -d || (k !== d && left < right) ? right : left + 1;
      let y = x - k;
      while (x < n && y < m && before.charCodeAt(endA - x - 1) === after.charCodeAt(endB - y - 1)) {
        x++;
        y++;
        if (++work === 512) {
          work = 0;
          yield;
        }
      }
      backward[index] = x;
      const forwardK = delta - k;
      if (!odd && forwardK >= -d && forwardK <= d) {
        const crossed = forward[offset + forwardK] ?? -1;
        if (crossed >= 0 && crossed >= n - x) return [a + crossed, b + crossed - forwardK];
      }
    }
  }
  return undefined;
};

// Emit only edits; unchanged intervals remain in the receiver. The range stack keeps depth off
// the host stack, while each bisect releases its frontiers before either child is processed.
export const transferTextWork = function* (
  before: string,
  after: string,
): IterableIterator<undefined, readonly TransferTextEdit[]> {
  if (before === after) return [];
  if (before.length > after.length && before.startsWith(after))
    return [[after.length, before.length - after.length, ""]];
  const pending: Range[] = [[0, before.length, 0, after.length]];
  const edits: TransferTextEdit[] = [];
  let work = 0;
  while (pending.length > 0) {
    const range = pending.pop();
    if (range === undefined) break;
    let [a, endA, b, endB] = range;
    // Native block equality avoids a JS comparison per retained unit without making one
    // whole-string native search the cooperation boundary. Only a mismatching block needs units.
    while (endA - a >= 512 && endB - b >= 512 && before.startsWith(after.slice(b, b + 512), a)) {
      a += 512;
      b += 512;
      yield;
    }
    while (a < endA && b < endB && before.charCodeAt(a) === after.charCodeAt(b)) {
      a++;
      b++;
      if (++work === 512) {
        work = 0;
        yield;
      }
    }
    while (
      endA - a >= 512 &&
      endB - b >= 512 &&
      before.endsWith(after.slice(endB - 512, endB), endA)
    ) {
      endA -= 512;
      endB -= 512;
      yield;
    }
    while (a < endA && b < endB && before.charCodeAt(endA - 1) === after.charCodeAt(endB - 1)) {
      endA--;
      endB--;
      if (++work === 512) {
        work = 0;
        yield;
      }
    }
    if (a === endA && b === endB) continue;
    if (a !== endA && b !== endB) {
      const split = yield* bisect(before, after, [a, endA, b, endB]);
      if (
        split !== undefined &&
        (split[0] !== a || split[1] !== b) &&
        (split[0] !== endA || split[1] !== endB)
      ) {
        pending.push([split[0], endA, split[1], endB], [a, split[0], b, split[1]]);
        continue;
      }
    }
    const insert = after.slice(b, endB);
    const prior = edits[edits.length - 1];
    if (prior !== undefined && prior[0] + prior[1] === a)
      edits[edits.length - 1] = [prior[0], endA - prior[0], prior[2] + insert];
    else edits.push([a, endA - a, insert]);
  }
  return edits;
};

// Synchronous internal consumers drain the same algorithm, never a second diff implementation.
export const transferTextEdits = (before: string, after: string): readonly TransferTextEdit[] => {
  const work = transferTextWork(before, after);
  let step = work.next();
  while (step.done !== true) step = work.next();
  return step.value;
};
