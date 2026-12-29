// SPDX-License-Identifier: Apache-2.0
import { byCanonical } from "../corpus/observe";

type Path = (string | number)[];
const select = (path: Path, source: Path) => ({
  path,
  sources: [source],
  kind: "select",
  reason: null,
});
const convert = (path: Path, source: Path = path, reason: string | null = null) => ({
  path,
  sources: [source],
  kind: reason === null ? "convert" : "conversion-failed",
  reason,
});
const pendingAt = (path: Path, state = "open") => ({ path, state });

// Each expectation describes the source mapping in the normalization seeds.
// In particular, converting a failed number retains the spelling, whereas
// a number still growing at EOF must stay withheld.
export function normalizedSource(text: string) {
  const changes: (ReturnType<typeof select> | ReturnType<typeof convert>)[] = [];
  const pending: ReturnType<typeof pendingAt>[] = [];
  let sourceCut: { path: Path; kind: string } | undefined;
  let value: object;
  switch (text) {
    case '{"data":{"Title":" Paris ","score":"7","lvl":"HIGH"}}':
      value = { title: "Paris", score: 7, level: 3 };
      changes.push(select([], ["data"]));
      for (const [key, field] of Object.entries({ title: "Title", score: "score", level: "lvl" }))
        changes.push(select([key], ["data", field]), convert([key], ["data", field]));
      break;
    case '{"args":"{\\"city\\":\\"Par':
      value = { args: { city: "Par" } };
      sourceCut = { path: ["args"], kind: "string" };
      pending.push(pendingAt([]), pendingAt(["args"]), pendingAt(["args", "city"]));
      changes.push(convert(["args"]));
      break;
    case '{"items":[{"n":"1"},{"n":"x"}],"a":2,"b":4}':
      value = { ns: [1, "x"], avg: 3, pick: 2 };
      changes.push(
        select(["ns"], ["items"]),
        select(["pick"], ["a"]),
        select(["avg"], ["a"]),
        select(["avg"], ["b"]),
        convert(["avg"], []),
      );
      for (const i of [0, 1]) {
        const from = ["items", i, "n"];
        changes.push(
          select(["ns", i], from),
          convert(["ns", i], from, i === 1 ? "number-syntax" : null),
        );
      }
      break;
    case '{"meta":{"id":9},"rows":[{"v":1},{"v":2':
      value = [{ v: 1, id: 9 }, { id: 9 }];
      sourceCut = { path: ["rows", 1, "v"], kind: "number" };
      pending.push(pendingAt([]), pendingAt([1]), pendingAt([1, "v"], "withheld"));
      changes.push(select([], ["rows"]), select([0, "v"], ["rows", 0, "v"]));
      for (const i of [0, 1])
        changes.push(select([i], ["rows", i]), select([i, "id"], ["meta", "id"]));
      break;
    case '{"tags":"a, b,c","words":["x","y"],"t":15}':
      value = { tags: ["a", "b", "c"], words: "x-y", t: 70 };
      for (const key of ["tags", "words", "t"]) changes.push(convert([key]));
      break;
    default:
      return undefined;
  }
  return {
    normalize: {
      present: true,
      value,
      pending: byCanonical(pending),
      changes: byCanonical(changes),
      sourceCut,
    },
  };
}
