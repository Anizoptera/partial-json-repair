// SPDX-License-Identifier: Apache-2.0
// The generator emits only open objects, ASCII keys, unsigned integers and
// unescaped strings. An object starts a new level only after a complete key.
export function openSnapshot(value: object, path: string[], kind: string, text = "") {
  const cut = text === "" ? { path, kind } : { path, kind, text };
  return { ok: true, value: { value, valueIndex: 0, complete: false, cut } };
}

export function deepSnapshot(prefix: string) {
  const root: Record<string, object> = {};
  const path: string[] = [];
  let node: Record<string, unknown> = root;
  const levels = prefix.split("{");
  for (const key of levels.slice(1, -1)) {
    if (key !== '"a":') throw new Error("Unexpected snapshot nesting");
    const child = {};
    node.a = child;
    node = child;
    path.push("a");
  }
  const fields = (levels.at(-1) ?? "").split(",");
  const tail = fields.pop() ?? "";
  Object.assign(node, JSON.parse("{" + fields.join(",") + "}") as object);
  return partial(root, node, path, tail);
}

function partial(root: object, node: Record<string, unknown>, path: string[], tail: string) {
  const end = tail.indexOf('"', 1);
  if (end < 0) return openSnapshot(root, path, "between", tail);
  const key = tail.slice(1, end);
  path.push(key);
  const token = tail.slice(end + 2);
  // A digit string can still grow. Until its comma arrives it has no value.
  if (!token.startsWith('"')) return openSnapshot(root, path, "missing", token);
  // A quote at the chunk boundary may belong to a doubled quote.
  const pending = token.length > 1 && token.endsWith('"');
  node[key] = pending ? token.slice(1, -1) : token.slice(1);
  return openSnapshot(root, path, "string", pending ? '"' : "");
}
