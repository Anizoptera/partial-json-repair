// SPDX-License-Identifier: Apache-2.0
import { rustExecutables } from "./transfer";
import { isDeepStrictEqual } from "node:util";
import { sourceData } from "./source-delivery";

// The main runner owns the fixture and its independent target. Pass the
// same bytes to the default-feature consumer without a second case dump.
export async function leanReader() {
  const build = Bun.spawn(
    [
      "bun",
      "scripts/rust/cargo.ts",
      "build",
      "--locked",
      "--manifest-path",
      "rust/bench/lean/Cargo.toml",
      "--message-format=json-render-diagnostics",
    ],
    { stderr: "inherit" },
  );
  const output = await new Response(build.stdout).text();
  const binary = rustExecutables(output).get("rust-lean");
  if ((await build.exited) !== 0 || binary === undefined)
    throw new Error("Missing rust-lean executable");
  return leanReplay(binary);
}

// Use the measured release executable when judging a performance claim.
export function leanReplay(binary: string) {
  return (job: string, input: string, expected: string) => {
    const actual = leanDelivery(binary, job, input);
    if (actual === undefined) return undefined;
    // An unreadable repair fails this job without discarding unrelated observations.
    const representation = { exact: false, nullPrototype: false };
    const target = sourceData(expected, representation);
    try {
      return { actual, matched: isDeepStrictEqual(sourceData(actual, representation), target) };
    } catch (error) {
      if (error instanceof SyntaxError) return { actual, matched: false };
      throw error;
    }
  };
}

export function leanDelivery(binary: string, job: string, input: string) {
  const [subject] = job.split(":");
  if (
    subject !== "ours" &&
    subject !== "ours-repair" &&
    !((subject === "ours-stream" || subject === "ours-view") && /@[1-9]\d*$/u.test(job))
  )
    return undefined;
  const child = Bun.spawnSync([binary, "answer:" + subject, job.split("@")[1] ?? "4096"], {
    stdin: Buffer.from(input),
    stderr: "inherit",
  });
  if (!child.success) throw new Error("Lean delivery failed for " + job);
  const result = child.stdout.toString().trimEnd();
  let actual = result;
  if (subject === "ours-stream" || subject === "ours-view") {
    const items = [],
      views = [];
    for (const line of result.split("\n")) {
      if (line.startsWith("view:")) views.push(line.slice(5));
      else items.push(line);
    }
    actual = "[" + items.join(",") + "]";
    if (subject === "ours-view") actual = `[${views.length},[${views.join(",")}],${actual}]`;
  }
  return actual;
}
