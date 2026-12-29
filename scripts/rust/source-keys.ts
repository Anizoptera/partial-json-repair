// SPDX-License-Identifier: Apache-2.0
import { DANGEROUS_KEY_NAMES } from "../../src/builder";
import { selectedSource } from "./source-selection";
import type { SourceFix } from "./source-cut";
import { sourceOffset } from "./source-spelling";
import type { CorpusOptions } from "../corpus/profile";

// Use decoded names for policy and original intervals for removal. A
// reserialized map would hide lost escapes, numbers and unrelated edits.
export function keyPolicy(
  profile: CorpusOptions,
  value: unknown,
  text: string,
  edits: SourceFix[],
  sourceEnd = Infinity,
) {
  const keys = new Set<string>([...DANGEROUS_KEY_NAMES, ...(profile.customDangerousKeys ?? [])]);
  const reject = profile.onDangerousKey === "reject";
  type Member = { path: SourceFix["path"]; start: number; end: number };
  const objects = new Map<number, Member[]>();
  selectedSource(value, text, [], false, undefined, (path, start, end, parent) => {
    if (typeof path.at(-1) !== "string") return;
    const members = objects.get(parent) ?? [];
    members.push({ path, start, end });
    objects.set(parent, members);
  });
  const removed: (Member & { at: number })[] = [];
  for (const members of objects.values()) {
    let kept = false;
    for (const [i, member] of members.entries()) {
      const { path, start, end } = member;
      if (!keys.has(String(path.at(-1)))) {
        kept = true;
        continue;
      }
      if (reject) {
        removed.push({
          path,
          at: start,
          start: members[0]?.start ?? start,
          end: members.at(-1)?.end ?? end,
        });
        break;
      }
      // Remove the preceding comma when there is a kept sibling, the
      // following comma otherwise. Consecutive drops then never overlap.
      removed.push({
        path,
        at: start,
        start: kept ? text.lastIndexOf(",", start) : start,
        end: !kept && i + 1 < members.length ? text.indexOf(",", end) + 1 : end,
      });
    }
  }
  let cursor = 0,
    index = 0,
    repaired = "";
  const fixes: SourceFix[] = [];
  for (const { start, end, at, path } of removed.toSorted((a, b) => a.start - b.start)) {
    if (start < cursor) {
      if (reject)
        fixes.push({ kind: "dangerous-key", offset: sourceOffset(edits, at, "start"), path });
      continue;
    }
    repaired += text.slice(cursor, start);
    cursor = end;
    const from = sourceOffset(edits, start, "start"),
      to = Math.min(sourceEnd, sourceOffset(edits, end, "end"));
    while ((edits[index]?.offset ?? Infinity) < to) {
      const fix = edits[index++];
      // Rejection still reports syntax inside the refused object, but
      // a blocked key cannot overwrite a previously admitted member.
      if (
        fix &&
        (fix.offset < from ||
          (reject && fix.kind !== "duplicate-key") ||
          (fix.kind.startsWith("unclosed-") && fix.path.length < path.length))
      )
        fixes.push(fix);
    }
    fixes.push({
      kind: "dangerous-key",
      offset: sourceOffset(edits, at, "start"),
      path,
      shift: from - to,
    });
  }
  fixes.push(...edits.slice(index));
  return { repaired: repaired + text.slice(cursor), fixes };
}
