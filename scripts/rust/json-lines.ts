// SPDX-License-Identifier: Apache-2.0
// JSON strings can contain literal U+2028 and U+2029 (e.g. gsoc-2018).
// Text readline splits there. Only LF frames records on this wire.
export async function* jsonLines(bytes: AsyncIterable<Uint8Array>) {
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let pending = "";
  for await (const chunk of bytes) {
    const text = decoder.decode(chunk, { stream: true });
    let start = 0;
    for (let end = text.indexOf("\n"); end !== -1; end = text.indexOf("\n", start)) {
      yield pending + text.slice(start, end);
      pending = "";
      start = end + 1;
    }
    pending += text.slice(start);
  }
  pending += decoder.decode();
  if (pending) throw new Error("Truncated JSONL. Regenerate the report from complete answers.");
}
