import { expect, test } from "bun:test";
import { readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { scratchDir } from "../../scripts/scratch";
import { observations } from "./observations";

test("replay never creates a cache, and the first refresh keeps already measured builds", () => {
  using scratch = scratchDir("pjr-replay-");
  const dir = scratch.path;
  {
    const file = join(dir, "cache");
    const open = (mode: "read" | "snapshot" | "live") =>
      observations<Record<string, number | null>>(file, mode);
    using cold = open("read");
    expect(cold.get("a")).toBeUndefined();
    expect(readdirSync(dir)).toEqual([]);
    writeFileSync(file + ".json", JSON.stringify({ a: 12 }));
    using prior = open("read");
    expect(prior.get("a")).toBe(12);
    expect(readdirSync(dir)).toEqual(["cache.json"]);
    using first = open("snapshot");
    using other = open("snapshot");
    first.put("b", null);
    first.publish();
    other.put("c", 0);
    other.publish();
    using replay = open("read");
    expect(["a", "b", "c"].map((key) => replay.get(key))).toEqual([12, null, 0]);
    expect(() => {
      replay.put("d", 3);
    }).toThrow();
  }
});

test("a stopped snapshot keeps completed batches, live work waits for its fingerprint", () => {
  using scratch = scratchDir("pjr-resume-");
  const dir = scratch.path;
  {
    const open = (mode: "read" | "snapshot" | "live") =>
      observations<Record<string, number>>(join(dir, "cache"), mode);
    {
      using stopped = open("snapshot");
      stopped.put("count", 1);
      stopped.publish();
      stopped.put("incomplete", 2);
    }
    using live = open("live");
    live.put("changed", 3);
    live.publish();
    using reader = open("read");
    expect(["count", "incomplete", "changed"].map((key) => reader.get(key))).toEqual([
      1,
      undefined,
      undefined,
    ]);
    live.finish();
    using after = open("read");
    expect(after.get("changed")).toBe(3);
  }
});
