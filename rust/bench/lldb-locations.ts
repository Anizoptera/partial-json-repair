/**
 * The distinct functions an lldb regex breakpoint resolved to, read from `breakpoint list` output:
 * each location keyed by its function name, generic arguments dropped so monomorphs count once,
 * plus the source file it sits in, because lldb prints short names (`next`) that two unrelated
 * functions share.
 *
 * Why: `calltrace.ts` single-steps the first location that fires, so a regex that also matches an
 * unrelated function (`Lines.*::next` matched std's `str::Lines::next` in the bench's case
 * builder) traces that function and prints a clean, wrong split. More than one entry here means
 * the regex must be narrowed before any trace.
 */
export function matchedFunctions(listing: string, symbol?: string): string[] {
  // lldb resolves a regex against inlined callees too: `first_span + 88 [inlined] run_start<…>` is
  // a copy of the matched `run_start` living inside `first_span`, the same function, not a second
  // one. Name such a location by the callee whenever the callee is what the regex matched; else by
  // its host (`feed + 132 [inlined] map<u8>` matched `feed`). Without this the tool refused every
  // function that one monomorph inlines and another keeps out of line.
  let pattern: RegExp | undefined;
  try {
    pattern = symbol === undefined ? undefined : new RegExp(symbol, "u");
  } catch {
    pattern = undefined;
  }
  const tail = symbol === undefined ? undefined : /(\w+)\$?$/u.exec(symbol)?.[1];
  // A function is its start address (location address minus its offset): a line's file names
  // an inlined callee or a macro for many locations of one function, so the file alone split one
  // function into several. The file stays the key only where lldb prints no address.
  const functions = new Map<string, { name: string; file: string; offset: number }>();
  for (const line of listing.split("\n")) {
    const match =
      /where = [^`\s]+`(.+?)(?: \+ (\d+))?(?= \[inlined\]| at |, address)(?:.*? at ([^:,\s]+):\d+)?/u.exec(
        line,
      );
    if (match === null) continue;
    const callee = /\[inlined\] (.+?) at /u.exec(line)?.[1];
    const calleeName = callee === undefined ? undefined : stripGenerics(callee).trim();
    // lldb prints the callee's short name while the regex may name its path (`operation::.*run_start$`),
    // so the callee also counts as matched when it equals the regex's last identifier.
    const viaCallee =
      calleeName !== undefined && (pattern?.test(calleeName) === true || calleeName === tail);
    const name = viaCallee ? calleeName : stripGenerics(match[1] ?? "").trim();
    const offset = Number(match[2] ?? 0);
    const file = match[3] ?? "";
    const address = /address = [^[\s]*\[0x([0-9a-f]+)\]/u.exec(line)?.[1];
    // An inlined copy sits at another function's address, so it is keyed by name and file.
    const key =
      address === undefined || viaCallee
        ? `${name} (${file})`
        : `${name}@${BigInt(`0x${address}`) - BigInt(offset)}`;
    const seen = functions.get(key);
    // The location nearest the function's start names its own file.
    if (seen === undefined || offset < seen.offset) {
      functions.set(key, { name, file, offset });
    }
  }
  const names = new Set<string>();
  for (const { name, file } of functions.values()) {
    names.add(file === "" ? name : `${name} (${file})`);
  }
  // Monomorphs of one generic function have different addresses but one name and file, so the
  // set counts them once.
  const list = [...names];
  list.sort();
  return list;
}

/** `next<a, b<c>>` → `next`; braces such as `{closure#0}` are kept, they are part of the name. */
function stripGenerics(name: string): string {
  let depth = 0;
  let out = "";
  for (const char of name) {
    if (char === "<") depth += 1;
    else if (char === ">") depth = Math.max(0, depth - 1);
    else if (depth === 0) out += char;
  }
  return out;
}
