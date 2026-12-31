#!/usr/bin/env bun
// SPDX-License-Identifier: Apache-2.0

/**
 * Detects retained Rust capability code in consumers that do not call it (HLD D5, R6).
 *
 * Each consumer is a tiny program doing one caller job. It is built twice in release with fat LTO:
 * once with only the features it calls, once with every production feature enabled but unused. The
 * all-features build must hold no extra crate code (verdict and its noise bound: `NOISE_BYTES`).
 * Why it matters: Cargo unifies features across a dependency graph, so any other crate enabling a
 * feature turns it on for this consumer too.
 *
 * Input comes from stdin so the optimiser cannot fold the parse away. Scratch lives in one temp
 * directory removed on exit, success or failure.
 */

import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { scratchDir } from "../scratch";

const root = join(import.meta.dir, "..", "..");
const crate = join(root, "rust", "crates", "partial-json-repair");
const cargo = join(import.meta.dir, "cargo.ts");

const manifest = Bun.TOML.parse(await Bun.file(join(crate, "Cargo.toml")).text()) as {
  features: Record<string, string[]>;
  "dev-dependencies": { tokio: { version: string } };
};
// These two set up the engine for our own tests (one reads in tiny slices); neither is a capability a
// caller leaves unused.
const allFeatures = Object.keys(manifest.features).filter(
  (name) => !["default", "conformance", "slice-edges"].includes(name),
);

interface Consumer {
  readonly name: string;
  readonly features: readonly string[];
  /** Extra consumer dependencies, as Cargo.toml lines. */
  readonly deps?: string;
  readonly body: string;
}

// One per caller job. A job whose consumer is missing here is unproved, not proved.
const consumers: readonly Consumer[] = [
  {
    name: "timed-preview",
    features: ["preview", "async", "std"],
    deps: `futures-core = "0.3"\ntokio = { version = "${manifest["dev-dependencies"].tokio.version}", features = ["rt", "time", "sync"] }`,
    body: `use futures_core::Stream;
    struct Input(tokio::sync::mpsc::UnboundedReceiver<Result<String, ()>>);
    impl Stream for Input {
        type Item = Result<String, ()>;
        fn poll_next(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
            self.0.poll_recv(cx)
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("timer runtime");
    let seen = runtime.block_on(async {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        sender.send(Ok(text)).expect("open source");
        drop(sender);
        let mut stream = pjr::NETWORK_PREVIEW.parse_stream_async(Input(receiver)).with_timer(tokio::time::sleep);
        let mut seen = 0;
        while let Some(event) = std::future::poll_fn(|cx| std::pin::Pin::new(&mut stream).poll_next(cx)).await {
            std::hint::black_box(event);
            seen += 1;
        }
        seen
    });
    exit(seen > 0)`,
  },
  {
    name: "transfer-decode",
    features: ["transfer-decode"],
    body: `let source = [Ok::<_, ()>(text.as_bytes())];
    let mut received = pjr::decode_updates(source);
    exit(received.read().is_some())`,
  },
  {
    name: "transfer-encode",
    features: ["transfer-encode"],
    body: `let value = pjr::AzaJsonDocument::from(pjr::AzaJson::String(text.as_str().into()));
    exit(pjr::encode_updates([value]).map(|packet| packet.len()).sum::<usize>() > 0)`,
  },
  {
    name: "normalize",
    features: ["normalize"],
    body: `let source = pjr::AzaJson::String(text.as_str().into());
    let rule = pjr::AzaJsonNormalizationRule { kind: pjr::AzaJsonNormalizationKind::Convert(&[pjr::AzaJsonNormalizationConversion::Trim]), ..Default::default() };
    exit(pjr::normalize(&rule, &source).value.is_some())`,
  },
  {
    name: "normalize-json",
    features: ["normalize-json"],
    body: `let source = pjr::AzaJson::String(text.as_str().into());
    let rule = pjr::AzaJsonNormalizationRule { kind: pjr::AzaJsonNormalizationKind::Convert(&[pjr::JSON]), ..Default::default() };
    exit(pjr::normalize(&rule, &source).value.is_some())`,
  },
  { name: "parse", features: [], body: "exit(pjr::parse(text.as_str()).is_ok())" },
  {
    name: "merge",
    features: ["merge"],
    body: `exit(pjr::merge_objects(text.as_bytes(), br#"{"k":1}"#).is_ok())`,
  },
  {
    name: "source-fragment-summary",
    features: ["select"],
    body: `let mut stream = pjr::AzaJsonParser::default()
        .select(vec![vec![]]).expect("root selector")
        .source_fragments().expect("scalar source")
        .stream_parser().with_summary();
    stream.feed(text.as_str()).for_each(|event| { std::hint::black_box(event); });
    exit(stream.end().any(|event| matches!(event, pjr::AzaJsonStreamEvent::Summary(_))))`,
  },
  {
    name: "source-stream",
    features: [],
    // Manual feeds cannot reveal preview work retained by the source driver.
    body: `exit(pjr::parse_stream(std::iter::once(Ok::<_, ()>(text))).next().is_some())`,
  },
  {
    name: "stream",
    features: [],
    body: `let mut stream = pjr::AzaJsonStreamParser::new(pjr::AzaJsonParser::default());
    let fed = stream.feed(text.as_str()).count();
    exit(fed + stream.end().count() > 0)`,
  },
  {
    name: "push-preview",
    features: ["preview", "std"],
    body: `let mut stream = pjr::STREAMING_PREVIEW.stream_parser().with_summary();
    let fed = stream.feed(text.as_str()).count();
    exit(fed + stream.end().count() > 0)`,
  },
  {
    name: "stream-preview",
    features: ["preview", "std"],
    body: `let mut stream = pjr::parse_stream(std::iter::once(Ok::<_, ()>(text))).with_previews();
    exit(stream.any(|event| { std::hint::black_box(event); true }))`,
  },
  {
    name: "async-preview",
    features: ["preview", "async", "std"],
    deps: 'futures-core = "0.3"',
    body: `use futures_core::Stream;
    struct Chunk(Option<String>);
    impl Stream for Chunk {
        type Item = Result<String, ()>;
        fn poll_next(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Ready(self.get_mut().0.take().map(Ok))
        }
    }
    let mut stream = pjr::parse_stream_async(Chunk(Some(text))).with_previews();
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        match std::pin::Pin::new(&mut stream).poll_next(&mut cx) {
            std::task::Poll::Ready(Some(event)) => { std::hint::black_box(event); exit(true); },
            std::task::Poll::Ready(None) => exit(false),
            std::task::Poll::Pending => {},
        }
    }`,
  },
  {
    name: "serde",
    features: ["serde"],
    deps: 'serde = "1"',
    body: "exit(pjr::from_str::<std::collections::BTreeMap<String, i64>>(&text).is_ok())",
  },
  {
    name: "report",
    features: ["report"],
    body: `let parser = pjr::AzaJsonParser { diagnostics: pjr::AzaJsonDiagnosticsMode::On, ..Default::default() };
    exit(parser.parse(text.as_str()).is_ok_and(|done| done.diagnostics.is_some()))`,
  },
  {
    name: "buffer-metrics",
    features: ["report"],
    body: `let mut stream = pjr::AzaJsonStreamParser::default().with_buffer_metrics();
    stream.feed(text.as_str()).for_each(drop);
    stream.end().for_each(drop);
    exit(stream.buffer_metrics().is_some_and(|metrics| metrics.retained_bytes == 0))`,
  },
  {
    name: "select",
    features: ["select"],
    body: `let parser = pjr::AzaJsonParser::default()
        .select(vec![vec![pjr::AzaJsonPathSegment::Key("a".into())]])
        .expect("static selector");
    exit(parser.parse(text.as_str()).is_ok())`,
  },
  {
    name: "edit",
    features: ["edit"],
    body: `let mut value = pjr::AzaJsonEditable::from(pjr::parse(text.as_str()).expect("JSON on stdin").value);
    value.insert("k", true);
    exit(value.into_document().root().pointer("/k").is_some())`,
  },
  {
    name: "unread",
    features: ["unread"],
    deps: `serde = { version = "1", features = ["derive"] }`,
    body: `#[derive(serde::Deserialize)]
    struct Known { a: i64 }
    exit(pjr::AzaJsonParser::default().parse_typed_listing_unread::<Known>(text.as_str())
        .is_ok_and(|read| read.value.converted.value.a + read.value.unread.len() as i64 > 0))`,
  },
  {
    name: "schema",
    features: ["schema"],
    body: `let schema = pjr::parse(r#"{"type":"object"}"#).expect("static schema").value;
    exit(pjr::AzaJsonParser::default().project_with(schema.root(), text.as_str()).is_ok())`,
  },
];

// Consumer names narrow an investigation; omitting them still qualifies the entire matrix.
const requested = process.argv.slice(2);
for (const name of requested) {
  if (!consumers.some((consumer) => consumer.name === name))
    throw new Error(`Unknown Rust size consumer: ${name}`);
}
const selected = consumers.filter(
  (consumer) => requested.length === 0 || requested.includes(consumer.name),
);

using folder = scratchDir("pjr-size-");
const scratch = folder.path;

const build = (consumer: Consumer, features: readonly string[], tag: string): string => {
  const dir = join(scratch, `${consumer.name}-${tag}`);
  mkdirSync(join(dir, "src"), { recursive: true });
  writeFileSync(
    join(dir, "Cargo.toml"),
    `[package]
name = "size-${consumer.name}"
edition = "2024"
publish = false

[dependencies]
pjr = { package = "partial-json-repair", path = ${JSON.stringify(crate)}, default-features = false, features = ${JSON.stringify(features)} }
${consumer.deps ?? ""}

[profile.release]
lto = "fat"
codegen-units = 1
panic = "abort"
strip = "debuginfo"

[workspace]
`,
  );
  writeFileSync(
    join(dir, "src", "main.rs"),
    `fn exit(ok: bool) -> ! {
    std::process::exit(i32::from(!ok))
}

fn main() {
    let text = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
    ${consumer.body}
}
`,
  );
  const result = spawnSync(
    "bun",
    [cargo, "build", "--quiet", "--release", "--manifest-path", join(dir, "Cargo.toml")],
    // One target dir for every consumer, so dependencies compile once per feature set.
    { stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: join(scratch, "target") } },
  );
  if (result.status !== 0) throw new Error(`size: ${consumer.name} (${tag}) failed to build`);
  const binary = join(scratch, `${tag}-${consumer.name}`);
  // The shared target dir overwrites the binary on the next build, so keep a copy per variant.
  copyFileSync(join(scratch, "target", "release", `size-${consumer.name}`), binary);
  return binary;
};

/** Crate source files named by panic locations: inlined code keeps its location, so this survives LTO. */
const sourceFiles = (binary: string): Set<string> =>
  new Set(
    spawnSync("strings", [binary], { encoding: "utf8" }).stdout.match(
      /\/source\/rust\/crates\/[\w/.-]+?\.rs/gu,
    ) ?? [],
  );

// Enabling one unrelated feature moved the parse consumer between -190 and +530 bytes (arm64,
// rust 1.97, fat LTO), with serde and schema making it SMALLER: LLVM layout noise, not retained
// code. So exact size equality cannot be the verdict. Two signals instead: a crate source file
// only the all-features build names (retained code with a panic site), and growth well past that
// noise. Mach-O compares section payload because segment padding can grow by a whole page.
const NOISE_BYTES = 2048;

const sectionBytes = (binary: string): number => {
  // Mach-O aligns segments to pages. A small section change can grow the file by a full page;
  // D5 concerns retained code/data, so keep that padding out of its code-retention verdict.
  const result = spawnSync("size", ["-m", binary], { encoding: "utf8" });
  if (result.status !== 0) throw new Error(`size: cannot read Mach-O sections: ${result.stderr}`);
  const sections = [...result.stdout.matchAll(/^\s*Section [^:]+: (\d+)/gmu)];
  if (sections.length === 0) throw new Error(`size: no Mach-O sections read from ${binary}`);
  return sections.reduce((sum, section) => sum + Number(section[1]), 0);
};

// Every consumer here is a program that links the standard library, and any crate beside it may turn
// `std` on. Without it the own build sets up less at run time (what CPU it runs on, caches), and that
// difference read as code kept by features nobody uses.
const ownFeatures = (consumer: Consumer): string[] => [...new Set([...consumer.features, "std"])];

let failed = false;
for (const consumer of selected) {
  const own = build(consumer, ownFeatures(consumer), "own");
  const all = build(consumer, allFeatures, "all");
  const ownFileBytes = statSync(own).size;
  const allFileBytes = statSync(all).size;
  const growth = allFileBytes - ownFileBytes;
  const ownPayload = process.platform === "darwin" ? sectionBytes(own) : ownFileBytes;
  const allPayload = process.platform === "darwin" ? sectionBytes(all) : allFileBytes;
  const retainedGrowth = allPayload - ownPayload;
  const ownFiles = sourceFiles(own);
  const leaked = [...sourceFiles(all)].filter((file) => !ownFiles.has(file));
  const sections = process.platform === "darwin" ? `, ${String(retainedGrowth)} section bytes` : "";
  const line = `size: ${consumer.name} [${consumer.features.join(", ")}]: ${String(growth)} file bytes${sections} more with every feature enabled; payload ${String(ownPayload)} own, ${String(allPayload)} all`;
  if (leaked.length === 0 && retainedGrowth <= NOISE_BYTES) {
    console.log(line);
    continue;
  }
  failed = true;
  console.error(
    `${line}. Inspect feature-dependent call paths and the reported source locations before attributing retained code. Keep optional implementations behind their capability values or entry points; diagnostics/mode.rs is the reporting example.` +
      (leaked.length > 0 ? `\n  only in the all-features build: ${leaked.join(", ")}` : ""),
  );
}
process.exitCode = failed ? 1 : 0;
