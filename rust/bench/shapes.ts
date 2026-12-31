// SPDX-License-Identifier: Apache-2.0
// Where a call costs far more than it has to, over every call and many shapes of text:
//   bun rust/bench/shapes.ts [base-ref] [group…] [--calls=selected,get]
//
// The rows of `insn.ts` and `balance.ts` guard the inputs somebody thought of. This finds the ones
// nobody did, without a base: a cost that grows faster than its text, and a call that a shape costs
// several times more than the plain read of the same text would explain. With a base it lists what moved.
//
// Instructions only, so it runs beside other work. Add a shape or a call in `shapes/src/main.rs`.
// To sample one cell: `<target>/rust-shapes run <shape> <call> <times>`.
import { mkdirSync } from "node:fs";
import { $ } from "bun";
import { stamp } from "../../scripts/owed";

const GROUPS = [
  "clean",
  "damaged",
  "one-damaged",
  "clean-lines",
  "damaged-lines",
  "text",
  "other-text",
];
/** The large text is eight times the small one: past this a byte of it costs more. */
const GROWS = 1.5;
/** Neighbours of a shape differ by up to twice. */
const FAR = 2.5;
const MOVED = 1.1;
const RECOUNTS = 3;
/** Instructions a byte below which a difference is nobody's. */
const SLIGHT = 1;
/** Cells told for each call, the worst first. Name a group to see more of it. */
const LISTED = Number(process.env.LISTED ?? 8);

type Cell = [small: number, large: number];
type Costs = Map<string, Map<string, Cell>>;

/** Parts of the names of the calls to count; none: every call. */
const only =
  process.argv
    .find((arg) => arg.startsWith("--calls="))
    ?.slice(8)
    .split(",") ?? [];
const args = process.argv.slice(2).filter((arg) => !arg.startsWith("--calls="));
const groups = args.filter((arg) => GROUPS.includes(arg));
const base = args.find((arg) => !GROUPS.includes(arg));
// Git would report a flag as an unknown revision, long after the call.
if (base?.startsWith("-") === true) {
  console.error("usage: bun rust/bench/shapes.ts [base-ref] [group…] [--calls=selected,get]");
  console.error(`groups: ${GROUPS.join(", ")}`);
  process.exit(2);
}
const repo = (await $`git rev-parse --show-toplevel`.text()).trim();
const home = `${process.env.TMPDIR ?? "/tmp"}/pjr-shapes`;

/** Copies one side, so that later edits touch nothing being measured, and builds it. */
async function build(side: "base" | "tree") {
  const tree = `${home}/${side}`;
  mkdirSync(`${tree}/rust/bench/lean/src`, { recursive: true });
  let from = `${repo}/rust`;
  const parts = ["crates", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"];
  if (side === "base") {
    from = `${home}/export/rust`;
    await $`rm -rf ${home}/export && mkdir -p ${home}/export`;
    await $`git -C ${repo} archive ${base} ${parts.map((part) => `rust/${part}`)} | tar -x -C ${home}/export`;
  }
  // By content: an unchanged file keeps its time, so Cargo rebuilds only what changed.
  await $`rsync -rlc --delete --exclude target ${parts.map((part) => `${from}/${part}`)} ${tree}/rust/`;
  await $`rsync -rlc --delete --exclude target ${repo}/rust/bench/shapes ${tree}/rust/bench/`;
  await $`rsync -c ${repo}/rust/bench/lean/src/rusage.rs ${tree}/rust/bench/lean/src/`;
  const done =
    await $`bun ${repo}/scripts/rust/cargo.ts build --release --manifest-path ${tree}/rust/bench/shapes/Cargo.toml --target-dir ${tree}/target`
      .quiet()
      .nothrow();
  if (done.exitCode !== 0) throw new Error(`${side} did not build\n${done.stderr.toString()}`);
  return `${tree}/target/release/rust-shapes`;
}

/** Each group in a process of its own: a process counts only itself. */
async function measure(binary: string, wanted: string[]): Promise<Costs> {
  const texts = await Promise.all(wanted.map((group) => $`${binary} ${group} ${only}`.text()));
  const costs: Costs = new Map();
  for (const line of texts.join("").trim().split("\n")) {
    const [shape = "", ...cells] = line.split(" ");
    const row = new Map<string, Cell>();
    for (const cell of cells) {
      const [call = "", small, large] = cell.split(/[=,]/u);
      row.set(call, [Number(small), Number(large)]);
    }
    costs.set(shape, row);
  }
  const counted = [...costs.values()].every((row) => (row.get("parse")?.[1] ?? 0) > 0);
  if (costs.size === 0 || !counted)
    throw new Error("nothing was counted: macOS counts instructions");
  return costs;
}

const middle = (values: number[]) => values.toSorted((a, b) => a - b)[values.length >> 1] ?? 0;
const groupOf = (shape: string) => shape.slice(0, shape.indexOf("/"));

/** What a call costs a shape beyond what the same call costs its neighbours, once the plain read of
 * that shape is taken into account. */
function excess(costs: Costs, shape: string, call: string) {
  const near = [...costs].filter(([other]) => groupOf(other) === groupOf(shape));
  const usual = (of: string) => middle(near.map(([, row]) => row.get(of)?.[0] ?? 0));
  const over = (of: string) => (costs.get(shape)?.get(of)?.[0] ?? 0) / usual(of);
  return call === "parse" ? over("parse") : over(call) / Math.max(1, over("parse"));
}

function list(title: string, found: [factor: number, call: string, text: string][]) {
  console.log(`\n${title}: ${found.length}`);
  const byCall = new Map<string, string[]>();
  for (const [, call, text] of found.toSorted((a, b) => b[0] - a[0]))
    byCall.set(call, [...(byCall.get(call) ?? []), text]);
  for (const [call, texts] of byCall) {
    const more = texts.length > LISTED ? ` and ${texts.length - LISTED} more` : "";
    console.log(`  ${call}: ${texts.slice(0, LISTED).join(", ")}${more}`);
  }
}

const binaries = await Promise.all([build("tree"), base === undefined ? undefined : build("base")]);
// One after the other: more processes than cores move the counts.
const wanted = groups.length > 0 ? groups : GROUPS;
const now = await measure(binaries[0], wanted);
const before = binaries[1] === undefined ? undefined : await measure(binaries[1], wanted);

const moves = ([, was]: Cell, [, is]: Cell) => is > was * MOVED && is - was > SLIGHT;
function keepLowest(costs: Costs, again: Costs) {
  for (const [shape, row] of again)
    for (const [call, [small, large]] of row) {
      const seen = costs.get(shape)?.get(call) ?? [small, large];
      costs.get(shape)?.set(call, [Math.min(seen[0], small), Math.min(seen[1], large)]);
    }
}
/** Groups in which a call got dearer. */
const suspects = () =>
  wanted.filter((group) =>
    [...now].some(
      ([shape, row]) =>
        groupOf(shape) === group &&
        [...row].some(([call, cell]) => {
          const old = before?.get(shape)?.get(call);
          return old !== undefined && moves(old, cell);
        }),
    ),
  );
// One count moves by a tenth with where memory lands: a loss has to stand in the lowest of several.
async function recount(times: number) {
  const doubted = suspects();
  const [tree, old] = binaries;
  if (times === 0 || doubted.length === 0 || old === undefined || before === undefined) return;
  keepLowest(now, await measure(tree, doubted));
  keepLowest(before, await measure(old, doubted));
  await recount(times - 1);
}
await recount(RECOUNTS);

const cells = [...now].flatMap(([shape, row]) =>
  [...row].map(([call, cell]) => ({ shape, call, cell })),
);
console.log(`${now.size} shapes, ${cells.length} cells, instructions a byte`);
list(
  `A byte costs over ${GROWS}x more in a text eight times longer`,
  cells
    .filter(({ cell: [small, large] }) => large > small * GROWS && large - small > SLIGHT)
    .map(({ shape, call, cell: [small, large] }) => [
      large / small,
      call,
      `${shape} ${small}→${large}`,
    ]),
);
list(
  `Over ${FAR}x what the call costs its neighbours`,
  cells
    .map(({ shape, call, cell }) => ({ shape, call, cell, over: excess(now, shape, call) }))
    .filter(({ over, cell }) => over > FAR && cell[0] > SLIGHT)
    .map(({ shape, call, cell, over }) => [
      over,
      call,
      `${shape} ${cell[0]} (${over.toFixed(1)}x)`,
    ]),
);
if (before !== undefined) {
  if (groups.length === 0 && only.length === 0) stamp("shapes");
  const moved = cells.flatMap(({ shape, call, cell }) => {
    const old = before.get(shape)?.get(call);
    // The larger text: a cost that grows shows there first.
    return old === undefined ? [] : [{ shape, call, old: old[1], new: cell[1] }];
  });
  const told = (rows: typeof moved): [number, string, string][] =>
    rows.map((row) => [
      Math.max(row.new / row.old, row.old / row.new),
      row.call,
      `${row.shape} ${row.old}→${row.new}`,
    ]);
  const worse = moved.filter((row) => moves([0, row.old], [0, row.new]));
  const better = moved.filter((row) => moves([0, row.new], [0, row.old]));
  list(`Better than ${base}`, told(better));
  list(`WORSE than ${base}`, told(worse));
  if (worse.length > 0) process.exitCode = 1;
}
