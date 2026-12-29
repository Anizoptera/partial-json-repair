// SPDX-License-Identifier: Apache-2.0
import type { Row } from "../corpus/record";
import type { CorpusOptions } from "../corpus/profile";
import { normalizedSource } from "./source-normalization";

// The same JSON under a different schema or mapping asks a different
// question. Bind reviewed cases to both inputs, independent of seed order.
const reviewed = new Set([
  "8453ee9ca2d3fca8",
  "5634c581fb100d11",
  "76bba289cb02c8ff",
  "a34522178a274c1f",
  "db968230d43e71da",
  "82484c7c0b971a09",
  "b9d7279e6f21132e",
  "88b787f9f66fd32f",
  "86d662643d093b08",
  "9c7e17d0d39cb485",
  "ec9338c18f577f78",
  "3264e2220e16155d",
  "426cc38604f4bab6",
  "ff99b2777aeabab6",
  "632a1d3e97c3dd91",
  "0cd16052121daaf9",
  "7fbcd2c31608f600",
  "4d0d3b0948f181d8",
  "7cd0b0a5dba2987c",
  "7c9d0bf9215b6797",
  "d1f8bc5db96f958b",
  "9c242b2959fba98f",
  "57ea14fad3499ac7",
  "09191e2359414f4e",
  "3de3be8fc4b05d22",
  "7fef624c8bed8441",
  "3a2bb0a653d98ef6",
]);

// Each open reading belongs to a specific split. Include the snapshot
// after end, where the completed value must still be available.
const absent = { kind: "absent" };
const done = (value: unknown) => ({ kind: "done", value });
const open = (text: string) => ({ kind: "string", text });
const fields = (members: Record<string, unknown>) => ({
  kind: "object",
  members: Object.entries(members),
});
const prefixes = new Map([
  [
    JSON.stringify(['{"note":null,"cou', 'nt":12,"title":"Hel', 'lo"}']),
    [
      fields({ title: absent, note: done(null), count: absent, body: absent }),
      fields({ title: open("Hel"), note: done(null), count: done(12), body: absent }),
    ],
  ],
  [
    JSON.stringify(['{"kind":"ci', 'rcle",', '"r":2}']),
    [fields({ kind: open("ci"), r: absent }), fields({ kind: done("circle"), r: absent })],
  ],
  [JSON.stringify(['{"kind":"bo', 'x","w":1}']), [fields({ kind: open("bo"), w: absent })]],
  // The tag gates the entire object. Only the URL is atomic after that.
  [
    JSON.stringify([
      '{"title":"Hi","kind":"im',
      'g","url":"http://ex',
      'ample.com","title":"A',
      '"}',
    ]),
    [
      absent,
      fields({ kind: done("img"), url: absent, title: done("Hi") }),
      fields({ kind: done("img"), url: done("http://example.com"), title: open("A") }),
    ],
  ],
]);

type Path = (string | number)[];
const departure = (kind: string, ...path: Path) => ({ path, kind, valueIndex: 0 });
const fit = (kind: string, ...path: Path) => ({ kind: "schema-" + kind, path, valueIndex: 0 });
const branch = departure("no-branch");
const invalid = (...path: Path) => departure("type", ...path);

// Only these schema fixtures have reviewed projections. Derive each
// switch's consequences separately so turning one off preserves the rest.
function projection(text: string, profile: CorpusOptions) {
  const flags = profile.recover;
  const cast = flags?.["schema-number-cast"] === true;
  const drop = flags?.["schema-extra-key"] === true;
  const alias = flags?.["schema-key-alias"] === true;
  const typo = flags?.["schema-key-typo"] === true;
  const fits: ReturnType<typeof fit>[] = [];
  const departures: ReturnType<typeof departure>[] = [];
  const unrecognized: { keyword: string; pointer: string; value: string | number }[] = [];
  let value: Record<string, unknown>;
  try {
    value = JSON.parse(text) as Record<string, unknown>;
  } catch {
    return undefined;
  }
  function extra(key: string) {
    if (drop) {
      delete value[key];
      fits.push(fit("extra-key", key));
    } else departures.push(departure("not-allowed", key));
  }
  function number(key: string, union = false) {
    if (cast) {
      value[key] = Number(value[key]);
      fits.push(fit("number-cast", key));
    } else departures.push(union ? branch : invalid(key));
  }
  function rename(key: string, target: string, kind: string) {
    value = Object.fromEntries(
      Object.entries(value).map(([name, item]) => [name === key ? target : name, item]),
    );
    fits.push(fit(kind, target));
  }
  switch (text) {
    // Length, format and range constraints never steer projection.
    case '{"name":"a","tree":{"kids":[{"kids":[]}]},"note":null}':
    case '{"name":"abcd","n":3,"tags":["a","a"],"meta":{"long":1}}':
      break;
    case '{"name":"c","tree":{"kids":[{}]},"note":1,"x":1}':
      departures.push(
        departure("enum", "name"),
        departure("missing", "tree", "kids", 0, "kids"),
        departure("no-branch", "note"),
      );
      extra("x");
      break;
    case '{"n":"1","a":1,"b":1,"t":[1,2],"u":[1,2]}':
      number("n");
      departures.push(invalid("a"), invalid("b"), invalid("t", 1), invalid("u", 1));
      break;
    case '{"a":1,"b":[[1]]}': {
      const loop = "loop that reads no input";
      unrecognized.push(
        { keyword: "futureKeyword", pointer: "/properties/a", value: 1 },
        { keyword: "$ref", pointer: "/properties/b/items", value: loop },
        { keyword: "$ref", pointer: "/properties/c", value: "https://example.com/s.json" },
        { keyword: "$ref", pointer: "/properties/d", value: loop },
      );
      departures.push(invalid("a"));
      break;
    }
    case '{"n":"1","s":2,"z":0}':
      number("n");
      departures.push(invalid("s"));
      break;
    case '{"a":"x"}':
      departures.push(departure("missing", "b"), invalid("a"));
      break;
    case '{"userName":"ann","age":"42","note":"x"}':
      if (alias) rename("userName", "user_name", "key-alias");
      else {
        departures.push(departure("missing", "user_name"));
        extra("userName");
      }
      extra("note");
      number("age");
      break;
    case '{"age":"4.5","user_name":"a","USER-NAME":"b"}':
      departures.push(invalid("age"));
      extra("USER-NAME");
      break;
    case '{"colr":"a","colur":"b"}':
      // colur is one edit from both color and colour.
      if (typo) rename("colr", "color", "key-typo");
      break;
    case '{"titel":"Hi","cuont":2}':
      if (typo) {
        rename("titel", "title", "key-typo");
        rename("cuont", "count", "key-typo");
      }
      break;
    case '{"n":"5"}':
      number("n", true);
      break;
    case '{"kind":"box","w":"5"}':
      number("w", true);
      break;
    case '{"userName":"z"}':
      if (alias) rename("userName", "user_name", "key-alias");
      else departures.push(branch);
      break;
    case '{"a":1,"x":2}':
      if (drop) extra("x");
      else departures.push(branch);
      break;
    default:
      return undefined;
  }
  return { value, fits, departures, unrecognized };
}

export function projectionDelivery(row: Row, profile: CorpusOptions) {
  const rule = row.schema ?? row.normalize;
  if (!rule) return undefined;
  const text = row.text ?? Buffer.from(row.bytes ?? "", "hex").toString();
  const key = Bun.SHA256.hash(JSON.stringify([row.chunks ?? text, rule]), "hex").slice(0, 16);
  if (!reviewed.has(key)) return undefined;
  if (row.normalize) return normalizedSource(text);
  if (row.chunks) {
    const readings = prefixes.get(JSON.stringify(row.chunks));
    if (!readings || !row.chunks.every((part) => typeof part === "string")) return undefined;
    const final = done(JSON.parse(row.chunks.join("")));
    return { partials: [...readings, final, final] };
  }
  // These seed sources are ASCII. Both units count the same positions.
  const at = (offset: number) => ({ offset, unit: row.bytes === undefined ? "utf16" : "byte" });
  const range = (start: number, end: number) => ({ start: at(start), end: at(end) });
  let span = range(0, text.length);
  let confidence = 1;
  const repairs: unknown[] = [];
  const errors: unknown[] = [];
  const laterValues: ReturnType<typeof range>[] = [];
  let result: object;
  let fits: ReturnType<typeof fit>[] = [];
  let departures: ReturnType<typeof departure>[] = [];
  let unrecognized: unknown[] = [];
  if (text === "Draft") {
    const issue = {
      kind: "unparsable-span",
      at: at(0),
      line: 1,
      column: 1,
      context: text,
      refused: "unquoted-root-string",
      path: [],
      valueIndex: 0,
    };
    errors.push(issue);
    departures.push(invalid());
    result = {
      ok: false,
      failure: { kind: "policy-refused", issue, recovered: { value: text, complete: true } },
    };
  } else if (text === '{"a":1') {
    repairs.push({ kind: "unclosed-object", at: at(text.length), path: [], valueIndex: 0 });
    confidence = 0.9;
    departures.push(departure("missing", "b"));
    result = { ok: true, value: { a: 1 }, complete: false, cut: { path: ["a"], kind: "number" } };
  } else if (text === 'Draft: {"thinking":"hm"} Final: {"answer":"42"}') {
    const second = range(text.lastIndexOf("{"), text.length);
    if (profile.recover?.["schema-candidate"] === true) {
      span = second;
      fits.push({ ...fit("candidate"), valueIndex: 1 });
      confidence = 0.9;
      result = { ok: true, value: { answer: "42" }, complete: true };
    } else {
      span = range(text.indexOf("{"), text.indexOf("}") + 1);
      laterValues.push(second);
      departures.push(departure("missing", "answer"));
      result = { ok: true, value: { thinking: "hm" }, complete: true };
    }
  } else {
    const projected = projection(text, profile);
    if (!projected) return undefined;
    ({ fits, departures, unrecognized } = projected);
    for (const change of fits) {
      if (change.kind === "schema-key-alias") confidence *= 0.97;
      if (change.kind === "schema-key-typo") confidence *= 0.9;
    }
    result = { ok: true, value: projected.value, complete: true };
  }
  const project = {
    ...result,
    ...(profile.locations === true && errors.length === 0 ? { span } : {}),
    ...(profile.diagnostics === false
      ? {}
      : {
          diagnostics: {
            repairs,
            errors,
            counts: { repairs: repairs.length + fits.length, errors: errors.length },
            entriesComplete: true,
            scanComplete: true,
            scope: "all",
            confidence,
            laterValues,
            departures,
            fits,
            unrecognized,
          },
        }),
    ...(laterValues.length > 0 ? { more: true } : {}),
  };
  return { schema: unrecognized, project };
}
