// SPDX-License-Identifier: Apache-2.0

/**
 * Orders keys by code point, which is the byte order of their UTF-8 text: what `serde_json`,
 * databases and the Rust package sort by. JavaScript's own string order compares UTF-16 units and
 * puts a character outside the basic plane (an emoji) before U+E000 to U+FFFF, so text sorted with
 * it would differ from the same value sorted anywhere else.
 */
export const sortedKeys = (left: string, right: string): number => {
  const shared = Math.min(left.length, right.length);
  let at = 0;
  while (at < shared && left.charCodeAt(at) === right.charCodeAt(at)) at++;
  // The first difference can be the second half of a pair whose first halves agree: compare from
  // the unit before it, then from the difference itself.
  const order = (from: number): number =>
    (left.codePointAt(from) ?? -1) - (right.codePointAt(from) ?? -1);
  return order(at - 1) || order(at);
};
