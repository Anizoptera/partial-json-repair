// SPDX-License-Identifier: Apache-2.0
import rust from "@ast-grep/lang-rust";
import { $ } from "bun";
import { parse, registerDynamicLanguage, type SgNode } from "@ast-grep/napi";

// Cached comparisons must work without compiling either historical checkout.
registerDynamicLanguage({ rust });
type Bindings = ReadonlyMap<string, string>;
// A changed adapter may establish its own minimum. Missing evidence cannot.
// Rust prints a path that holds a macro variable with spaces, `typed_struct :: ours`. The source of
// an older revision has none, so spelling alone must not make one call look like two.
const spelled = (binding: string) => binding.replaceAll(/\s*::\s*/gu, "::");

export function compareBinding(prior: string | undefined, current: string | undefined) {
  if (prior === undefined || current === undefined) return "unknown";
  return spelled(prior) === spelled(current) ? "same" : "changed";
}

const named = (node: SgNode) => node.children().filter((child) => child.isNamed());
const strings = (node: SgNode) =>
  named(node)
    .filter((n) => n.kind() === "string_literal")
    .map((n) => n.text().slice(1, -1));

export function profileBindings(source: string, programs = "") {
  const root = parse("rust", source).root();
  const runs = new Map<string, string>();
  const profile = named(root).find(
    (n) => n.kind() === "function_item" && n.field("name")?.text() === "profile",
  );
  const body = profile?.field("body");
  if (!body) return runs;
  const tables = new Map<string, SgNode>();
  for (const item of [...named(root), ...named(body)]) {
    if (item.kind() !== "const_item" && item.kind() !== "let_declaration") continue;
    const key = item.field("name") ?? item.field("pattern");
    let value = item.field("value");
    // Preflight reads the table arguments only. Rust expands the macro
    // and records the actual selection, including conditional compilation.
    const table = value?.find({
      rule: { kind: "macro_invocation", has: { field: "macro", regex: "^subjects$" } },
    });
    const tokens = table?.find({ rule: { kind: "token_tree" } })?.text();
    if (tokens !== undefined) {
      const expression = tokens.startsWith("[") ? tokens : tokens.slice("(@one ".length, -1);
      value =
        parse("rust", "const ENTRY: _ = " + expression + ";")
          .root()
          .child(0)
          ?.field("value") ?? null;
    }
    if (key && value) tables.set(key.text(), value);
  }

  // Follow the iterator receiver back to its first table. Unrelated modes
  // reuse names, and Rust's find() keeps the first match, even within a mode.
  const dispatch = tables.get("Some((run, adapter))") ?? tables.get("Some(run)");
  if (!dispatch) return runs;
  const order: string[] = [];
  let call = dispatch;
  for (;;) {
    const method: SgNode | null = call.field("function");
    const receiver: SgNode | null = method?.field("value") ?? null;
    if (!receiver) break;
    const operation = method?.field("field")?.text();
    if (operation === "iter") order.unshift(receiver.text());
    if (operation === "chain") {
      const args = call.field("arguments");
      const table = args && named(args)[0];
      if (!table) return runs;
      order.unshift((table.field("value") ?? table).text());
    }
    call = receiver;
  }
  for (const table of order) {
    const value = tables.get(table);
    if (!value) return new Map<string, string>();
    const array = value.kind() === "reference_expression" ? value.field("value") : value;
    if (!array || array.kind() !== "array_expression") return new Map<string, string>();
    for (const item of named(array)) {
      const subject = item.kind() === "identifier" ? tables.get(item.text()) : item;
      const fields = subject?.field("body");
      if (!fields) continue;
      const field = (key: string) =>
        named(fields)
          .find((n) => n.field("field")?.text() === key)
          ?.field("value")
          ?.text();
      const name = field("name")?.slice(1, -1);
      const run = field("run");
      if (name !== undefined && run !== undefined && !runs.has(name)) runs.set(name, run);
    }
  }
  // Direct profile branches precede the table lookup.
  for (const condition of body.findAll({ rule: { kind: "binary_expression" } })) {
    if (condition.range().start.index >= dispatch.range().start.index) break;
    if (
      condition.field("left")?.text() !== "subject" ||
      condition.field("operator")?.text() !== "=="
    )
      continue;
    const label = condition.field("right")?.text().slice(1, -1);
    if (label !== undefined) runs.set(label, "profile:" + label);
  }
  const getter = body.find({
    rule: { kind: "let_condition", has: { field: "pattern", regex: "^Some\\(krate\\)$" } },
  });
  const engines = getter?.find({ rule: { kind: "array_expression" } });
  if (getter && engines) {
    const suffixes = getter.findAll({ rule: { kind: "arguments" } }).flatMap((n) => strings(n));
    for (const engine of strings(engines))
      for (const suffix of suffixes) runs.set(engine + suffix, "profile:" + engine + suffix);
  }
  if (programs) addPrograms(runs, parse("rust", programs).root(), tables.get("TEXT_JOBS"));
  return runs;
}

// Program names and text deliveries are constructed dynamically by the runner.
function addPrograms(runs: Map<string, string>, root: SgNode, text?: SgNode) {
  const arrays = new Map<string, SgNode>();
  for (const item of named(root)) {
    if (item.kind() !== "const_item") continue;
    const array = item.field("value")?.find({ rule: { kind: "array_expression" } });
    const name = item.field("name");
    if (array && name) arrays.set(name.text(), array);
  }
  const jobs = (key: string) =>
    arrays
      .get(key)
      ?.children()
      .flatMap((n) => (n.kind() === "tuple_expression" ? strings(n).slice(0, 1) : [])) ?? [];
  const textJobs = [...(text ? strings(text) : []), ...jobs("QUERIES")];
  for (const [name, run] of runs)
    if (textJobs.some((job) => name === job || name.endsWith("-" + job)))
      runs.set(name + "-text", run);
  const engines = arrays.get("JQ_ENGINES");
  if (!engines) return;
  const factory = named(root).find(
    (n) => n.kind() === "function_item" && n.field("name")?.text() === "jq_subject",
  );
  const parsers = factory
    ?.find({ rule: { kind: "match_expression" } })
    ?.findAll({ rule: { kind: "match_pattern" } })
    .flatMap((n) => strings(n));
  if (!parsers) return;
  for (const engine of strings(engines)) {
    for (const job of [
      ...jobs("JQ_JOBS"),
      ...jobs("JQ_TEXT_JOBS").map((j) => j + "-text"),
      ...(parsers.includes(engine) ? ["parse"] : []),
    ]) {
      const name = engine + "-" + job;
      if (!runs.has(name)) runs.set(name, "jobs::jq_subject");
    }
  }
}

export function leanBindings(source: string) {
  const runs = new Map<string, string>();
  const root = parse("rust", source).root();
  const run = root.find({
    rule: {
      kind: "let_declaration",
      has: {
        field: "value",
        kind: "match_expression",
        has: { field: "value", regex: "^subject$" },
      },
    },
  });
  for (const arm of run?.field("value")?.findAll({ rule: { kind: "match_arm" } }) ?? []) {
    const label = arm.field("pattern")?.find({ rule: { kind: "string_literal" } });
    const adapter = arm.field("value");
    if (label && adapter)
      runs.set(
        label.text().slice(1, -1),
        adapter
          .find({ rule: { kind: "token_tree" } })
          ?.text()
          .slice(1, -1) ?? adapter.text(),
      );
  }
  return runs;
}

const sources = ["rust/bench/src/main.rs", "rust/bench/src/jobs.rs"] as const;
export async function bindingsAt(commit: string) {
  const read = (file: string) =>
    commit
      ? $`git -C ${import.meta.dir} show ${commit}:${file}`.nothrow().quiet().text()
      : Bun.file(`${import.meta.dir}/../../${file}`).text();
  const [main, programs] = await Promise.all([read(sources[0]), read(sources[1])]);
  return profileBindings(main, programs);
}

// Most minima differ in library code alone. Resolve both dispatch files
// together so identical sources share a lookup without a persistent cache.
export async function historicalBindings(revisions: Set<string>) {
  const history = new Map<string, Bindings>();
  if (revisions.size === 0) return history;
  const commits = [...revisions];
  const paths = commits.flatMap((c) => sources.map((file) => c + ":" + file));
  const input = Buffer.from(paths.join("\n") + "\n");
  const ids = (
    await $`git -C ${import.meta.dir} cat-file --batch-check="%(objectname)" < ${input}`.text()
  )
    .trimEnd()
    .split("\n");
  if (ids.length !== paths.length) throw new Error("Incomplete Git response for benchmark history");
  const shared = new Map<string, Promise<Bindings>>();
  await Promise.all(
    commits.map(async (commit, i) => {
      const key = ids.slice(i * sources.length, (i + 1) * sources.length).join(":");
      const runs = shared.get(key) ?? bindingsAt(commit);
      shared.set(key, runs);
      history.set(commit, await runs);
    }),
  );
  return history;
}
