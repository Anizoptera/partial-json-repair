// Top-down split of one bench row's cycles, without root: `bun rust/bench/topdown.ts <subject>:<case>[@<chunk>]`.
// Why: instruction counts cannot see mispredicted branches or stalls, so a design whose premise is
// branch or memory cost needs this split. Xcode's `xctrace` "CPU Counters"
// template records a launched process with no sudo in its "CPU Bottlenecks" mode: per sample, the
// shares of cycles lost to instruction delivery, discarded (mispredicted) work, processing stalls,
// and useful work. The `profile:` loop runs about five seconds and the case setup is a small part of
// that, so the process-wide sum stands for the loop. Needs the full Xcode app (the Command Line
// Tools have no `xctrace`); it reuses the bench binary `cargo` builds.
import { $ } from "bun";
import { join } from "node:path";
import { scratchDir } from "../../scripts/scratch";
import { benchFiles, nativeSources } from "./bench-files";

// Without the published files every `file/*` row ends as an unknown case.
process.env.BENCH_FILES ??= await benchFiles();
process.env.PJR_NATIVE_SRC ??= await nativeSources();

const row = process.argv[2];
if (row === undefined || !row.includes(":"))
  throw new Error("usage: bun rust/bench/topdown.ts <subject>:<case>[@<chunk>]");
const [spec, chunk] = row.split("@");
const root = join(import.meta.dir, "../..");
const xcode = (await $`mdfind "kMDItemCFBundleIdentifier == 'com.apple.dt.Xcode'"`.text())
  .split("\n")
  .find((path) => path.endsWith(".app"));
if (xcode === undefined) throw new Error("topdown: no Xcode app found; xctrace ships only with it");
const developer = join(xcode, "Contents/Developer");
const build =
  await $`bun ${join(root, "scripts/rust/cargo.ts")} build --release --bin rust-prior-art --message-format=json --manifest-path ${join(root, "rust/bench/Cargo.toml")}`.text();
const binary = build
  .split("\n")
  .filter((line) => line.startsWith("{"))
  .map((line) => JSON.parse(line) as { reason?: string; executable?: string | null })
  .find(
    (entry) => entry.reason === "compiler-artifact" && typeof entry.executable === "string",
  )?.executable;
if (typeof binary !== "string") throw new TypeError("cargo named no bench executable");
using folder = scratchDir("pjr-topdown-");
{
  const trace = join(folder.path, "t.trace");
  const env = {
    ...process.env,
    DEVELOPER_DIR: developer,
    ...((chunk ?? "") === "" ? {} : { PJR_BENCH_CHUNK: chunk }),
  };
  await $`xcrun xctrace record --template ${"CPU Counters"} --output ${trace} --launch -- ${binary} profile:${spec}`
    .env(env)
    .quiet();
  const xml =
    await $`xcrun xctrace export --input ${trace} --xpath ${'/trace-toc/run[@number="1"]/data/table[@schema="CounterMetricAggregatedForProcess"]'}`
      .env(env)
      .text();
  const sums = [0, 0, 0, 0];
  let samples = 0;
  for (const match of xml.matchAll(/<uint64-array[^>]*>([0-9 ]+)<\/uint64-array>/gu)) {
    const values = (match[1] ?? "").split(" ").map(Number);
    values.forEach((value, i) => {
      sums[i] = (sums[i] ?? 0) + value;
    });
    samples++;
  }
  const total = sums.reduce((a, b) => a + b, 0);
  if (samples === 0 || total === 0) throw new Error("topdown: the trace held no counter samples");
  // Column order from the trace's own chart map (`areaGraphSepcIndexTometricIndex` 4:0 3:1 1:2
  // 2:3 over its legend 1 delivery, 2 discarded, 3 processing, 4 useful); no control loop with
  // known mispredicts has confirmed it yet.
  const names = ["useful", "processing", "delivery", "discarded"];
  const share = sums.map((value, i) => `${names[i]} ${((100 * value) / total).toFixed(1)}%`);
  console.log(`${row}: ${samples} samples; ${share.join(", ")}`);
}
