/**
 * The published JSON files rival suites benchmark on, fetched once into a `$TMPDIR` cache and
 * verified by digest, so `insn.ts` and `ab.ts` can always read them (`main.rs` turns each into a
 * `file/<stem>` case when `BENCH_FILES` names the directory).
 *
 * Why fetched and never stored: they are third-party data (`main.rs` `BENCH_FILES` comment), and
 * every case a rival's own suite measures needs our row (`rust/bench/AGENTS.md`, coverage list).
 * Why pinned by commit and SHA-256: a case whose bytes drift changes every count cached against
 * it, so an unpinned fetch would void comparisons silently.
 */
import { mkdirSync, renameSync } from "node:fs";
import { join } from "node:path";
import { scratchDir } from "../../scripts/scratch";

// sonic-rs `benchmarks/benches/testdata`, the files its benches read (`deserialize_value.rs`,
// `serialize_value.rs`, `deserialize_struct.rs`, `get_from.rs`, `value_operator.rs`), at the
// revision those benches were read. Files in that directory no
// bench reads are left out: a case nobody compares only adds count time.
const SONIC = "cec949bef7d4d81cd785fe727f41723fdeb20e53";
const BASE = `https://raw.githubusercontent.com/cloudwego/sonic-rs/${SONIC}/benchmarks/benches/testdata`;
const FILES: Record<string, string> = {
  book: "479bd84036f232d5c7297e97bf94e07cc308238f8448b5b81e34092cf757c29f",
  canada: "bd4f364718711da4bca3c40ee737ef7f0eef3d3f9303067269581be73d65546d",
  citm_catalog: "831f4a8f271d6650d49b87c3af6b6adaaea122e563dd85fa03dc62b03c3ab7ef",
  github_events: "9be6807cf1495ab135c55d3899c4c358f27f7b4ef5ca2e864b090bf4c23d41cc",
  golang_source: "23e8e3541eac3570958d6d430fc82867874be78a435580279b20f1efe5a6169f",
  lottie: "7617a0bd9c5fadd1e20a9beccf127e4ab2eec90ae54aa3b251416c3246f8b716",
  twitter: "584c28f40d3e00dd6aed43b80cec9f8df9e5c2c9967320f9c41c881fd02c4392",
  // The rest of upstream's testdata directory: no upstream bench reads them, but its
  // `test_node_from_files3` walks the whole directory, so the port's copy of that test needs them all.
  "gsoc-2018": "594d927f032552e7771d248fe554d55ebdcd80e08ce809deef82221aa82892c7",
  poet: "fa6931ec5bd40caee98c1ef317df8c090399c6e3264b191f65d797fd3d76f9d1",
  string_escaped: "4d11157c850e8fbb02bdf0670c30faec163120afc7b7e6db83bf16ec3d36add5",
  string_unicode: "4d11157c850e8fbb02bdf0670c30faec163120afc7b7e6db83bf16ec3d36add5",
  synthea_fhir: "0de4b98398ed0d4f76989e7e1b78e4f00d32f138990a36d150c9fd51d0f9c4a2",
  twitterescaped: "2a288b5af4691c55b6f40fa534225b3e08b8d8b7f7ca4ed29bc5c7c81566ed4a",
};

// simd-json `data/` and jiter `crates/jiter/benches/` files the rivals' own suites read, each a
// case stressing ONE operation (jiter: float, integer, big-integer, short-number, string, Unicode
// and literal arrays; simd-json: number-dense meshes, wide records, logs), so a lever on that
// operation has a row that isolates it. jiter stems carry a `jiter-` prefix because names such as
// `pass1` or `unicode` say nothing alone. Files duplicating a sonic-rs file above are left out.
const RIVAL_BASES: Record<string, string> = {
  "simd-json":
    "https://raw.githubusercontent.com/simd-lite/simd-json/00a71f6a931f7f365c23d7fc8d1f84ad693304d3/data",
  // yyjson's own benchmark suite (`ibireme/yyjson_benchmark` `data/json`); its other eight files are
  // the sonic-rs and simd-json files above.
  yyjson:
    "https://raw.githubusercontent.com/ibireme/yyjson_benchmark/aeefe6a44f37fccf1f9d730766abab9ffea43c6b/data/json",
  jiter:
    "https://raw.githubusercontent.com/pydantic/jiter/ffaf768d349a16b9323d69db038ca4df802c8285/crates/jiter/benches",
};
const RIVAL_FILES: Record<string, [string, string]> = {
  fgo: ["yyjson", "4d0153f122aa4f049888dce8162d38b677e0127e2be90ae3afd998813f44a738"],
  otfcc: ["yyjson", "7cbdeac112ab424d7cc94c99f675b2b0b4b0315055437725cd47648426c831df"],
  apache_builds: ["simd-json", "f8e3422ac7d3c3550674afcb37e979e4e9bbeccffdb66933423495d55b6f5c74"],
  event_stacktrace_10kb: [
    "simd-json",
    "edd16e434ad01290670e9cd88a5a66eccdc8f080cfc62b0e65ef434a8876a5e9",
  ],
  hdfs_log: ["simd-json", "d76ce7f9a1e072d0c95917778afec5529cca4584937a5967beeababce00b9970"],
  instruments: ["simd-json", "f3069235d4e2695d36c0c7735a435a7abb279fc4d64bbcf4ed9f888b8da1fdb9"],
  log: ["simd-json", "f8da973ddc6eb58555c1112c3f47669e3dc1de683f6cd5973cd01f896b283831"],
  marine_ik: ["simd-json", "61590a397542ae274ccd8a47ba9f64e7c9216a223a5e7e702dea5b2375411d62"],
  mesh: ["simd-json", "45bc8bf429340a874a7af8ea7056d60497402f80f55dba1e6ecc4ca8f1e46aff"],
  "mesh.pretty": ["simd-json", "b08b8b1881b131f82f8a6b8f8b0226235488154d7363cc8302153e724776ae8e"],
  numbers: ["simd-json", "82e9ddfe00963110ed8a0704e7df4d1ad1af9c0f336d1b24431ebc63cf430a2b"],
  random: ["simd-json", "61a3544f2bc987b7378c66a9025b1f23eb5456d4f0443595c06d6fc20f3b0a68"],
  "update-center": [
    "simd-json",
    "e7b6a037bfdb5abdf122fa3445ddfacea78522a23df31c4799884c4ebf4c01fa",
  ],
  "jiter-bigints_array": [
    "jiter",
    "483dbd4c63a29320c57ef64b6d379cecbc25fc3b9368a836c8a65104bbfffa28",
  ],
  "jiter-doubles_array": [
    "jiter",
    "9b26808ad305e3412bd11bc2aee20fcb8e95e52fc521b9ac330cba7cb9ad4892",
  ],
  "jiter-floats_array": [
    "jiter",
    "e43124e6117e67fd03a7b49ee214cb2b96beecc70b430f170b6d5692f91d2d8d",
  ],
  "jiter-long_significand_floats": [
    "jiter",
    "71dc3e1e4389f5ee6d2ba615f6ab3efcd154934e49f796630b6ad47a7c11c5d7",
  ],
  "jiter-massive_ints_array": [
    "jiter",
    "725257ff2e2a3b7dc4e8672041c7160571648946074cb02164882faf46f94653",
  ],
  "jiter-medium_response": [
    "jiter",
    "9a49cd232e47aa13f8ceb8bd6d662f282b91e259f6cd1151485630ea208e2574",
  ],
  "jiter-pass1": ["jiter", "a46f670e9676dd3d5a22ccbd44be74391cd57867f0a20ee9c5bba2c1e9742239"],
  "jiter-pass2": ["jiter", "7f9deff2652df58a02ca676ff9494de3d93f18db64c7f20f9596dffb8c92f187"],
  "jiter-sentence": ["jiter", "f72e71124c1f9cb2eaaf9b07f39a3290ed3e834328ee09fc002daf61b9b8d1af"],
  "jiter-short_floats": [
    "jiter",
    "7a4999d183e232b56db4bdd79743c688fc6327c7bc0b240028b8c9446f376bad",
  ],
  "jiter-short_numbers": [
    "jiter",
    "ddb21e7ed0355fe371d013a930bcf7d1ebc896e5798c8cb5fb62c55d0897aeb2",
  ],
  "jiter-string_array": [
    "jiter",
    "c3fe097094f613c8ec7580b025e8fac3173cdaf758179b323bda8555ca95fa85",
  ],
  "jiter-string_array_unique": [
    "jiter",
    "97b8e4e860b58c3fa0ac536a6f2b61a213ebf35d252f6c26fe2f29223d231769",
  ],
  "jiter-true_array": ["jiter", "64070a741cf7e2477e4f8296794c9a9c74756a9461b11b8175e69edd22d4d36f"],
  "jiter-true_object": [
    "jiter",
    "dabc5bf95db84faa629d9608b839866fe7e5dd57eb5c9986a439fc81ba711d22",
  ],
  "jiter-unicode": ["jiter", "7f6a8badf247c084d64b7205dd5b9665f6d54b42c464aa58406d3bb643c3611f"],
  "jiter-unicode_dense": [
    "jiter",
    "20e7ef643d8c37192320e80e8244f431613135c2422b71056257ef8417e426c6",
  ],
  "jiter-x100": ["jiter", "0750bb468efa2c2786736b59982d901aa2994006dbd008969e23002556b09baf"],
};

// rsonpath's benchmark datasets (`rsonpath-benchmarks/src/dataset.rs`), gzipped on Zenodo; pinned by
// the digest of the decompressed file, as rsonpath pins it. Its twitter and canada are the files above.
const ZENODO: Record<string, [string, string]> = {
  "rsonpath-ast": [
    "https://zenodo.org/record/8395641/files/ast.json.gz",
    "c3ff840d153953ee08c1d9622b20f8c1dc367ae2abcb9c85d44100c6209571af",
  ],
  "rsonpath-bestbuy": [
    "https://zenodo.org/record/8327309/files/bestbuy_short.json.gz",
    "ca0ec3d84e2212c20b50bce81e69d5cba6c3131a0fe6d47580c97a145be662b2",
  ],
  "rsonpath-google_map": [
    "https://zenodo.org/record/8327309/files/google_map_short.json.gz",
    "8a23f138d97bbc35572ff04acacfe82877eab0c0f410741c1a9e52a0ad2a48c1",
  ],
  "rsonpath-walmart": [
    "https://zenodo.org/record/8327309/files/walmart_short.json.gz",
    "acf0afde1e83cd0a2dde829b63846acb6cf98fc7c9d210f3c230c285b903aff6",
  ],
};

// The C and C++ rivals `build.rs` links (`native/shim.cpp`), at the revisions the TypeScript
// baseline pins (`bench/prior-art/native.ts` `NATIVE_LIBRARIES`: yyjson 0.13.0, simdjson 5.0.1).
const YYJSON =
  "https://raw.githubusercontent.com/ibireme/yyjson/6447536015f3d600f3d65323b10976103b337ca7/src";
const SIMDJSON =
  "https://raw.githubusercontent.com/simdjson/simdjson/8c512a3227ad322bfcb43c57c71fac67a83b5b8e/singleheader";
const NATIVE: Record<string, [string, string]> = {
  "yyjson.c": [YYJSON, "d2d58ef0a3b2267862dc363832c4f3185fd375aea933d5d3419d1a940d6ece2e"],
  "yyjson.h": [YYJSON, "ef803cda5c06b8962face6dfa39c3284b3bcf3e73f4d7317664690cc779679ca"],
  "simdjson.cpp": [SIMDJSON, "369d633ca839595cadda035feee0cf3a90614b6264ba3cdff2295ba0ce4a382a"],
  "simdjson.h": [SIMDJSON, "5c736b99cae80fff22d2dc321e8d7fa6f6c15b5493f7a5d00dc2f24253206f8d"],
};

/** The directory holding the native rivals' sources at their pinned digests (`PJR_NATIVE_SRC`). */
export async function nativeSources(): Promise<string> {
  const dir = join(process.env.TMPDIR ?? "/tmp", "pjr-native-src");
  mkdirSync(dir, { recursive: true });
  await Promise.all(
    Object.entries(NATIVE).map(([name, [base, digest]]) =>
      ensure(dir, name, `${base}/${name}`, digest),
    ),
  );
  return dir;
}

// The JSON5 conformance suite (`json5/json5-tests`), pinned by the tarball's digest. Its files
// are single values of a few bytes, so they are joined into arrays by verdict:
// `json5-valid.json` (its `.json` and `.json5` files: a JSON5 document) and `json5-invalid.json`
// (its `.txt` and `.js` files, which JSON5 rejects: damage for the recovering rows).
const JSON5_TESTS = [
  "https://codeload.github.com/json5/json5-tests/tar.gz/ceb24d4080137d70833f86c25659c1331b80a387",
  "30d041035ce29dc4f01d1836b7885c89689fc1bdee4c384bc2bc113c737c0a28",
] as const;

// A reader extracting the first object can answer a standalone case
// even when it loses the rest of the combined suite.
const objectCases = [
  "reserved-unquoted-key",
  "single-quoted-key",
  "trailing-comma-object",
  "unquoted-keys",
];
export const json5Repairs = ["structure", ...objectCases].map((name) => "file/json5-" + name);

async function json5Suite(dir: string): Promise<void> {
  const valid = join(dir, "json5-valid.json");
  const invalid = join(dir, "json5-invalid.json");
  const structure = join(dir, "json5-structure.json");
  const individual = (name: string) => join(dir, "json5-" + name + ".json");
  const outputs = [valid, invalid, structure, ...objectCases.map((name) => individual(name))];
  if ((await Promise.all(outputs.map((file) => Bun.file(file).exists()))).every(Boolean)) return;
  await ensure(dir, "json5-tests.tgz", JSON5_TESTS[0], JSON5_TESTS[1]);
  // Extracted beside the cache, so the joined files rename into it without crossing a filesystem.
  using extracted = scratchDir(".json5-", dir);
  const into = extracted.path;
  {
    // A relative name: the `tar` that Git brings to Windows reads neither a drive nor a backslash.
    const tar = Bun.spawnSync(["tar", "-xzf", "../json5-tests.tgz"], { cwd: into });
    if (tar.exitCode !== 0) throw new Error(`bench-files: tar failed: ${tar.stderr.toString()}`);
    const files = [...new Bun.Glob("*/*/*.{json,json5,txt,js}").scanSync(into)]
      .map((file) => file.replaceAll("\\", "/"))
      .toSorted();
    const contents = await Promise.all(
      files.map(async (file) => ({ file, text: (await Bun.file(join(into, file)).text()).trim() })),
    );
    const joined = (include: (file: string) => boolean) => {
      const docs = contents.filter(({ file }) => include(file)).map(({ text }) => text);
      if (docs.length === 0)
        throw new Error("Missing JSON5 cases. Check the pinned suite directories.");
      // The comma on its own line: a file may end inside a line comment.
      return `[\n${docs.join("\n,\n")}\n]\n`;
    };
    // Keep the entire categories, including failures. A reader's output must
    // never select which examples enter the shared comparison.
    await keep(
      structure,
      joined(
        (f) =>
          f.endsWith(".json5") && ["arrays", "objects", "comments"].includes(f.split("/")[1] ?? ""),
      ),
    );
    await keep(
      valid,
      joined((f) => f.endsWith(".json") || f.endsWith(".json5")),
    );
    await keep(
      invalid,
      joined((f) => f.endsWith(".txt") || f.endsWith(".js")),
    );
    await Promise.all(
      objectCases.map(async (name) => {
        const doc = contents.find(({ file }) => file.endsWith("/objects/" + name + ".json5"));
        if (!doc) throw new Error("Missing pinned JSON5 object " + name);
        await keep(individual(name), doc.text);
      }),
    );
  }
}

const sha256 = (bytes: Uint8Array) => new Bun.CryptoHasher("sha256").update(bytes).digest("hex");

/** The cache directory holding every file above with its pinned digest; fetches what is missing. */
export async function benchFiles(): Promise<string> {
  const dir = join(process.env.TMPDIR ?? "/tmp", `pjr-bench-files-${SONIC.slice(0, 12)}`);
  mkdirSync(dir, { recursive: true });
  // The files are independent, so all are checked and fetched at once.
  await Promise.all([
    ...Object.entries(FILES).map(([stem, digest]) =>
      ensure(dir, `${stem}.json`, `${BASE}/${stem}.json`, digest),
    ),
    ...Object.entries(RIVAL_FILES).map(([stem, [rival, digest]]) =>
      ensure(
        dir,
        `${stem}.json`,
        `${RIVAL_BASES[rival]}/${stem.replace(/^jiter-/u, "")}.json`,
        digest,
      ),
    ),
    ...Object.entries(ZENODO).map(([stem, [url, digest]]) =>
      ensure(dir, `${stem}.json`, url, digest),
    ),
    json5Suite(dir),
  ]);
  return dir;
}

if (import.meta.main) console.log(await benchFiles());

/** One file at its pinned digest in `dir`: kept when the held copy matches, else fetched and checked. */
async function ensure(dir: string, name: string, url: string, digest: string): Promise<void> {
  const path = join(dir, name);
  const held = Bun.file(path);
  if ((await held.exists()) && sha256(await held.bytes()) === digest) return;
  let response = await fetch(url);
  // Many runners ask for the same files at once, and the host turns some away for a while.
  for (let wait = 1; response.status >= 500 && wait <= 32; wait *= 2) {
    // oxlint-disable-next-line no-await-in-loop -- each try waits for the one before it
    await Bun.sleep(wait * 1000);
    // oxlint-disable-next-line no-await-in-loop -- as above
    response = await fetch(url);
  }
  if (!response.ok) throw new Error(`bench-files: ${name} answered ${String(response.status)}`);
  const fetched = new Uint8Array(await response.arrayBuffer());
  const bytes = url.endsWith(".gz") ? Bun.gunzipSync(fetched) : fetched;
  const got = sha256(bytes);
  if (got !== digest) throw new Error(`bench-files: ${name} has digest ${got}, pinned ${digest}`);
  await keep(path, bytes);
}

/** Written beside, then renamed, so a concurrent run never reads half a file. Under a name of its own,
 * since that run may be fetching the same one. */
async function keep(path: string, content: string | Uint8Array): Promise<void> {
  const part = `${path}.${process.pid}.part`;
  await Bun.write(part, content);
  renameSync(part, path);
}
