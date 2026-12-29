// SPDX-License-Identifier: Apache-2.0
import type { AzaJsonSwitchableRepair } from "../../src/types";
import { ANY, ANY_DEPTH } from "../../src/index";

type Reading = { value: unknown; complete: boolean; cut?: unknown };
type Answer = Reading & {
  ok: boolean;
  span?: unknown;
  limited?: unknown;
  failure?: {
    kind: string;
    resource?: string;
    limit?: number;
    at?: unknown;
    issue?: { refused?: string; at?: unknown; path?: unknown };
    recovered?: Reading;
  };
  diagnostics?: {
    repairs: { kind: string; at: unknown }[];
    errors: { kind: string; at: unknown }[];
    counts: unknown;
    entriesComplete: boolean;
  };
};
type Inspect = (answer: Answer, surface: string) => unknown;
const both = ["parse", "repair"];
const at = (offset: number, unit = "utf16") => ({ offset, unit });
const span = (start: number, end: number) => ({ start: at(start), end: at(end) });

// A repair success delivers JSON text. A failure carries the decoded value even on repair.
export const content: Inspect = (answer, surface) => {
  if (!answer.ok) return [answer.failure?.kind, answer.failure?.recovered?.value];
  const value: unknown =
    surface === "repair"
      ? JSON.parse(
          answer.value as string,
          (_key: string, v: unknown, context?: { source: string }) => {
            if (typeof v === "string" && v.startsWith("#")) return "#" + v;
            return typeof v === "number" && !Number.isFinite(v) ? "#exact:" + context?.source : v;
          },
        )
      : answer.value;
  return ["ok", value];
};
const ok = (value: unknown) => ["ok", value];
const refused = (value: unknown) => ["policy-refused", value];

type Check = {
  setting: string;
  source: string | string[];
  control: string;
  id: string;
  change: unknown;
  surfaces: string[];
  inspect: (answer: unknown, surface: string) => unknown;
  expected: [unknown, unknown];
  side: string | undefined;
};
export const checks: Check[] = [];
function pair(
  setting: string,
  source: Check["source"],
  control: string,
  id: string,
  change: unknown,
  expected: Check["expected"],
  inspect = content,
  surfaces = both,
  side?: string,
) {
  checks.push({
    setting,
    source,
    control,
    id,
    change,
    expected,
    surfaces,
    side,
    inspect: (answer, surface) => inspect(answer as Answer, surface),
  });
}

const script = '{"a":"x\\\ny \\x41\\v\\0 \\01","b":"p\\\r\nq"}';
const decoded = { a: "xy A\v\0 \\01", b: "pq" };
const members = '["a": 1, "b": 2], [["c": 3]]';
const grouped = [[{ a: 1, b: 2 }], [[{ c: 3 }]]];
// These sources need the named repair. Refusal must identify it and preserve the reading.
function repair(
  kind: AzaJsonSwitchableRepair,
  seed: string,
  source: string,
  value: unknown,
  written = value,
  rejected = value,
  side?: string,
) {
  for (const surface of both)
    pair(
      "recover." + kind,
      source,
      seed + "#full",
      seed + "#no-" + kind,
      false,
      [
        [ok(surface === "repair" ? written : value), true],
        [refused(rejected), kind],
      ],
      (a, s) => [
        content(a, s),
        a.ok ? a.diagnostics?.repairs.some((r) => r.kind === kind) : a.failure?.issue?.refused,
      ],
      [surface],
      side,
    );
}
repair("unclosed-string", "s90", '"abc ', "abc ");
repair("missing-quote", "s298", '["hello]', ["hello"]);
repair("missing-brackets", "s137", "1,2,3", [1, 2, 3]);
repair("escaped-delimiter", "s41", "[-Infinity\\,2]", ["#-inf", 2], [null, 2]);
repair("non-json-whitespace", "s46", "\u200042\u3000", 42);
repair("bracket-mismatch", "c250", '[{"b":2]', [{ b: 2 }]);
repair("invalid-number", "c81", "[-]", ["-"]);
repair("leading-dot-number", "s35", '{"a":+.5,"nested":[+01,+1.,.1e400]}', {
  a: 0.5,
  nested: ["+01", 1, "#exact:0.1e400"],
});
repair("dropped-member", "s277", "[1, .", [1]);
repair("non-json-literal", "s76", "[1, -Inf", [1, "#-inf"], [1, null], [1, "-Inf"]);
repair("quote-mismatch", "s324", '{"a":"\',\\u', { a: "" });
repair("string-concatenation", "s326", '{"a":"x\\n" + "y', { a: "x\ny" });
repair("foreign-quote", "s286", "{“a”:“b”,‘c’:‘it’s’}", { a: "b", c: "it’s" });
repair("doubled-quote", "s289", '{"a":"he said ""hi""","b":["x""y"]}', {
  a: 'he said "hi"',
  b: ["x", "y"],
});
repair("unescaped-quote", "s258", '{"a": "say "hi" ok", "b": 1}', { a: 'say "hi" ok', b: 1 });
repair("javascript-escape", "s292", script, decoded);
const splitEscape = ['{"a":"x\\x4', '1y\\v\\0z", "k\\x41":"l1\\\nl2", "b":"\\x4"}\n'];
const splitValue = { a: "xAy\v\0z", kA: "l1l2", b: "\\x4" };
repair("javascript-escape", "s305", splitEscape.join(""), splitValue);
repair("ellipsis-removed", "s293", '{"a":[1, 2, ...],"b": ..., "c":[…],"d":[...e]}', {
  a: [1, 2],
  c: [],
  d: ["...e"],
});
repair(
  "wrapper-call",
  "s294",
  '{"id": ObjectId("507f"), "n": NumberLong(5), "t": new Date(1), "f": f(x), "m": new Date(2020, 0, 1)}',
  { id: "507f", n: 5, t: 1, f: "f(x)", m: "new Date(2020, 0, 1)" },
);
repair("tuple", "s295", '{"a": (1, "x", (2, y)), "b": "(z)"}', { a: [1, "x", [2, "y"]], b: "(z)" });
repair("members-in-array", "s297", members, grouped);
repair("premature-close", "s299", '{"a":1}, "b":2}', { a: 1, b: 2 });

pair(
  "recover.guessed-string-end",
  '{"g": "digraph {\n  a -> b\n}',
  "s160",
  "s160#guessed-string-end",
  true,
  [ok({ g: "digraph {\n  a -> b\n}" }), ok({ g: "digraph {\n  a -> b" })],
);
pair("recover.unquoted-root-string", "...]", "c42", "c42#unquoted-root-string", true, [
  refused("..."),
  ok("..."),
]);

// An unfinished numeric spelling changes both the retained type and where to resume.
const leading = "[1, 01";
const cut: Inspect = (a, s) => {
  const reading = a.ok ? a : a.failure?.recovered;
  const issue = a.failure?.issue;
  return [
    content(a, s),
    reading?.complete,
    reading?.cut,
    a.ok ? a.span : [issue?.refused, issue?.at, issue?.path],
  ];
};
const literal = [ok([1, "01"]), false, { kind: "string", path: [1] }, span(0, leading.length)];
pair(
  "recover.leading-zero-number",
  leading,
  "s92",
  "s92#leading-zero-number",
  true,
  [literal, [ok([1, 1]), false, { kind: "number", path: [1] }, span(0, leading.length)]],
  cut,
);
pair(
  "repairBroken",
  leading,
  "s92",
  "s92#flag-repairBroken",
  false,
  [
    literal,
    [refused([1, "01"]), false, { kind: "string", path: [1] }, ["invalid-number", at(4), [1]]],
  ],
  cut,
);

function project(
  kind: AzaJsonSwitchableRepair,
  text: string,
  base: string,
  id: string,
  before: unknown,
  after: unknown,
) {
  pair(
    "recover." + kind,
    text,
    base,
    id,
    kind === "schema-key-typo",
    [ok(before), ok(after)],
    content,
    ["project"],
  );
}
project(
  "schema-key-alias",
  '{"userName":"z"}',
  "s194",
  "s194#no-schema-key-alias",
  { user_name: "z" },
  { userName: "z" },
);
project(
  "schema-key-typo",
  '{"titel":"Hi","cuont":2}',
  "s202",
  "s202#typo",
  { titel: "Hi", cuont: 2 },
  { title: "Hi", count: 2 },
);
project(
  "schema-number-cast",
  '{"n":"5"}',
  "s192#no-schema-key-typo",
  "s192#no-schema-number-cast",
  { n: 5 },
  { n: "5" },
);
project(
  "schema-extra-key",
  '{"a":1,"x":2}',
  "s195#no-schema-key-typo",
  "s195#no-schema-extra-key",
  { a: 1 },
  { a: 1, x: 2 },
);
project(
  "schema-candidate",
  'Draft: {"thinking":"hm"} Final: {"answer":"42"}',
  "s184#no-schema-key-typo",
  "s184#no-schema-candidate",
  { answer: "42" },
  { thinking: "hm" },
);

pair("exactNumbers", "0.", "s275", "s275#exact", true, [ok(0), ok("#exact:0")], content, ["parse"]);
pair(
  "nullPrototype",
  "{",
  "c185",
  "c185#nullproto",
  true,
  [ok({}), ok({ "#proto": "#np" })],
  content,
  ["parse"],
);
pair("objectOnly", "[", "c38", "c38#object-only", true, [ok([]), ["no-match", undefined]]);
pair("requiredKeys", "[", "c38", "c38#required-id", ["id"], [ok([]), ["no-match", undefined]]);
pair("cutSuffix", '"abc ', "s90", "s90#suffix", "…", [ok("abc "), ok("abc …")]);
pair("onDangerousKey", '{"ok":1,"__proto__":1', "s172", "s172#full", "drop", [
  ok({ ok: 1, ["__proto__"]: 1 }),
  ok({ ok: 1 }),
]);
const member = '{"a": 1}';
pair("customDangerousKeys", member, "c77#full", "c77#customkey", ["a"], [ok({ a: 1 }), ok({})]);
pair("skip", member, "c77", "c77#skip", [["a"]], [ok({ a: 1 }), ok({})], content, ["parse"]);
const controls = "\0\u0001\u0002\u0003";
pair("safeText", controls, "c35", "c35#safetext", true, [refused(controls), refused("")]);

// Report truncation limits stored entries only. Counts still describe both source commas.
const quoted = "{\"a\": 'b', 'c': \"d\"}";
const count = { repairs: 2, errors: 0 };
pair("diagnostics", quoted, "c263", "c1#flag-diagnostics", false, [count, undefined], (a) =>
  a.ok ? a.diagnostics?.counts : a.failure,
);
pair(
  "locations",
  quoted,
  "c263",
  "c1#flag-locations",
  false,
  [span(0, quoted.length), undefined],
  (a) => (a.ok ? a.span : a.failure),
);
pair(
  "maxDiagnostics",
  "[,,1]",
  "s256",
  "s256#diagcap",
  1,
  [
    [count, true, [at(1), at(2)]],
    [count, false, [at(1)]],
  ],
  (a) => [
    a.diagnostics?.counts,
    a.diagnostics?.entriesComplete,
    a.diagnostics?.repairs.map((r) => r.at),
  ],
);

const limited: Inspect = (a, s) =>
  a.failure?.kind === "limit-reached"
    ? [
        a.failure.kind,
        a.failure.resource,
        a.failure.limit,
        a.failure.at,
        a.failure.recovered?.value,
      ]
    : [content(a, s), a.limited];
const normal = (value: unknown) => [ok(value), undefined];
pair(
  "maxDepth",
  "see [[[{a:1}]]] here",
  "s101",
  "s101#depth",
  3,
  [normal([[[{ a: 1 }]]]), [ok([[[]]]), [{ kind: "depth-cut", path: [0, 0, 0], at: at(7) }]]],
  limited,
);
// A long numeric spelling spends the budget before rounding to 1. Its cut belongs to the next root.
const roots = "1." + "0".repeat(40) + '\n{"a":2}\n';
const later = [ok({ a: 2 }), [{ kind: "scalar-cut", path: [], at: at(0) }]];
pair("maxScalar", roots, "s229", "s229#scalar", 8, [normal(1), later], limited);
pair(
  "failFast",
  roots,
  "s229#scalar",
  "s229#scalar-failfast",
  true,
  [later, ["limit-reached", "scalar", 8, at(0), undefined]],
  limited,
);
// Rust preserves byte length. TypeScript uses the platform decoder.
for (const [side, replacement] of [
  ["TypeScript", "�"],
  ["Rust", "?"],
] as const) {
  repair(
    "invalid-escape",
    "s51",
    "5b225c75e5225d",
    ["\\u" + replacement],
    undefined,
    undefined,
    side,
  );
  const error = ["invalid-utf8", at(2, "byte")];
  pair(
    "maxErrors",
    "5b2281225d",
    "s48",
    "s48#errors1",
    1,
    [
      [normal([replacement]), error],
      [["limit-reached", "errors", 1, at(2, "byte"), [replacement]], error],
    ],
    (a, s) => [limited(a, s), a.diagnostics?.errors.map((e) => [e.kind, e.at])[0]],
    both,
    side,
  );
}

// Last-value selection and source occurrences diverge only on replacement.
const duplicate = '{"a":1,"a":2}';
for (const surface of both) {
  const match = (n: number, start: number) => ({
    value: surface === "repair" ? String(n) : n,
    path: ["a"],
    valueIndex: 0,
    selectors: [0],
    span: span(start, start + 1),
  });
  const final = [match(2, 11)];
  const selected: Inspect = (a, s) => (Array.isArray(a.value) ? ok(a.value) : content(a, s));
  pair(
    "select",
    duplicate,
    "s17",
    "s17#selectdeep",
    [[ANY_DEPTH, "a"]],
    [ok({ a: 2 }), ok(final)],
    selected,
    [surface],
  );
  pair(
    "occurrences",
    duplicate,
    "s17#selectdeep",
    "s17#select-occurrences",
    true,
    [ok(final), ok([match(1, 5), ...final])],
    selected,
    [surface],
  );
}

// A prefix with no enclosing container supplies no root for a selector to visit.
const absent = ["no-json-found", undefined];
pair("select", "tru", "s271", "s271#selectany", [[ANY]], [absent, absent]);

// Combine feed and end for delivery. The last fragment or stop can occur on either.
type Event = Answer & { kind?: string };
function stream(
  setting: string,
  source: string[],
  control: string,
  id: string,
  change: unknown,
  expected: Check["expected"],
  inspect?: (events: Event[]) => unknown,
) {
  checks.push({
    setting,
    source,
    control,
    id,
    change,
    expected,
    side: undefined,
    surfaces: [inspect === undefined ? "views" : "delivery"],
    inspect: (events) => (inspect === undefined ? events : inspect(events as Event[])),
  });
}
const values = (events: Event[]) =>
  events.map((a) => (a.kind === "summary" ? a : content(a, "parse")));
const summary = (total: number) => ({
  kind: "summary",
  complete: true,
  roots: total,
  matches: 0,
  unmatched: [],
});
const hello = ['{"a":"he', "llo"];
const word = ok({ a: "hello" });
stream(
  "keepScriptEscapes",
  splitEscape,
  "s305#chunks",
  "s305#chunks-keepescapes",
  true,
  [[ok(splitValue)], [ok({ a: "x\\x41y\\v\\0z", "k\\x41": "l1\\\nl2", b: "\\x4" })]],
  values,
);
stream(
  "summary",
  hello,
  "s98#chunks",
  "s98#chunks-summary",
  true,
  [[word], [word, summary(1)]],
  values,
);
stream(
  "keepScriptEscapes",
  [script],
  "s292#chunks",
  "s292#chunks-keepescapes",
  true,
  [[ok(decoded)], [ok({ a: "x\\\ny \\x41\\v\\0 \\01", b: "p\\\r\nq" })]],
  values,
);
stream(
  "maxBuffer",
  ["123456789"],
  "s70#chunks-summary",
  "s70#chunks-summary-buffer",
  8,
  [
    [ok(123456789), summary(1)],
    [absent, summary(0)],
  ],
  values,
);
// Even the first nested object spends two key units, two entries and two scalars.
// The second group cannot fit. A fail-fast stop must still retain the first.
stream(
  "failFast",
  [members],
  "s297#chunks-retained",
  "s297#chunks-retained-failfast",
  true,
  [
    [[ok([grouped[0], []]), [{ kind: "retained-cut", path: [1, 0], at: { ...at(19), chunk: 0 } }]]],
    [["limit-reached", "retained", 8, { ...at(19), chunk: 0 }, grouped[0]], "stream-closed"],
  ],
  (events) =>
    events.map((a) =>
      a.failure?.kind === "stream-closed"
        ? "stream-closed"
        : a.failure
          ? [
              a.failure.kind,
              a.failure.resource,
              a.failure.limit,
              a.failure.at,
              (a.failure.recovered?.value as unknown[])?.[0],
            ]
          : limited(a, "parse"),
    ),
);

function pieces(events: Event[]) {
  const result: unknown[] = [];
  let active: { id: number; text: string } | undefined;
  for (const a of events) {
    if (!a.ok) return a.failure;
    const v = a.value as {
      kind?: string;
      id: number;
      text: string;
      path: string[];
      valueIndex: number;
      complete: boolean;
      value: unknown;
    };
    if (v.kind === "start" && !active) {
      active = { id: v.id, text: "" };
      result.push([v.path, v.valueIndex]);
    } else if (v.kind === "data" && active && active.id === v.id) active.text += v.text;
    else if (v.kind === "end" && active && active.id === v.id) {
      result.push([active.text, v.complete]);
      active = undefined;
    } else if (v.kind === undefined && !active) result.push([v.path, v.valueIndex, v.value, a.cut]);
    else return "invalid fragment order";
  }
  return active ? "unterminated fragment" : result;
}
const part = (text: string, index = 0, complete = false) => [
  [["a"], index],
  [text, complete],
];
const fragments = "s98#chunks-fragments";
stream(
  "fragments",
  hello,
  "s98#chunks-selectdeep",
  fragments,
  true,
  [[[["a"], 0, "hello", { kind: "string", path: ["a"] }]], part("hello")],
  pieces,
);
stream(
  "fragments",
  hello,
  fragments,
  "s98#chunks-source-fragments",
  "source",
  [part("hello"), part('"hello')],
  pieces,
);
stream(
  "cutSuffix",
  hello,
  fragments,
  fragments + "-suffix",
  "…",
  [part("hello"), part("hello…")],
  pieces,
);
const digits = "1234567890".repeat(3);
const survivor = part("2", 1, true);
stream(
  "maxRetained",
  ['{"a":' + digits, '}\n{"a":2}\n'],
  "s218#chunks-fragments",
  "s218#chunks-fragments-retained",
  8,
  [[...part(digits, 0, true), ...survivor], survivor],
  pieces,
);

// Views expose each pending token before EOF and one final snapshot.
const snapshot = (value: unknown, token?: unknown) => ({
  ok: true,
  value: {
    value,
    valueIndex: 0,
    complete: token === undefined,
    ...(token === undefined ? {} : { cut: token }),
  },
});
const arrayPath = ["array", 1];
stream("view", ['{"partial": "data", "array": [1, 2'], "c2#chunks", "c2#chunks-view", "owned", [
  null,
  [
    snapshot({ partial: "data", array: [1] }, { kind: "missing", path: arrayPath, text: "2" }),
    snapshot({ partial: "data", array: [1, 2] }, { kind: "number", path: arrayPath }),
  ],
]);
const pending = { kind: "missing", path: ["malformed"] };
const finalView = snapshot({ malformed: "invalid_value", valid: "success" });
const snapshots = [
  snapshot({}, pending),
  snapshot({}, { ...pending, text: "invalid_value" }),
  snapshot({ malformed: "invalid_value" }, { kind: "missing", path: ["valid"] }),
  finalView,
  finalView,
];
stream(
  "cutSuffix",
  ['{"malformed": ', "invalid_value", ', "valid": ', '"success"}'],
  "c12#chunks-view",
  "c12#chunks-view-suffix",
  "…",
  [snapshots, snapshots],
);
