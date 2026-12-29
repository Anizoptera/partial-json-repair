// SPDX-License-Identifier: Apache-2.0
import type { Value } from "./source-delivery";
import type { Row } from "../corpus/record";

// Use the original transport for both split marks and diagnostic offsets.
export function encodedInput(row: Pick<Row, "bytes" | "chunks">) {
  if (row.bytes !== undefined) return row.bytes;
  if (!row.chunks || !row.chunks.some((part) => typeof part !== "string")) return undefined;
  return row.chunks
    .map((part) => (typeof part === "string" ? Buffer.from(part).toString("hex") : part.bytes))
    .join("");
}

export function wide32(hex: string) {
  return hex.startsWith("0000feff") || hex.startsWith("fffe0000");
}

// Keep the BOM until the spelling reader accounts for it. Never measure
// a replacement character by re-encoding it as three new UTF-8 bytes.
export function byteText(hex: string) {
  const bytes = Buffer.from(hex, "hex");
  if (wide32(hex)) {
    let text = "";
    for (let i = 0; i + 4 <= bytes.length; i += 4) {
      const code = bytes[0] === 0 ? bytes.readUInt32BE(i) : bytes.readUInt32LE(i);
      text +=
        code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff) ? "�" : String.fromCodePoint(code);
    }
    return bytes.length % 4 ? text + "�" : text;
  }
  if (hex.startsWith("fffe") && !hex.startsWith("fffe0000")) return bytes.toString("utf16le");
  const text = bytes.toString();
  if (!text.includes("�") || Buffer.from(text).equals(bytes)) return text;
  // One decoded unit per byte proves that every replacement consumed
  // exactly one malformed byte. Longer sequences need their own ranges.
  return text.length === bytes.length ? text : undefined;
}

export function byteOffset(hex: string, text: string, index: number) {
  if (wide32(hex)) return Math.min(hex.length / 2, 4 * Array.from(text.slice(0, index)).length);
  if (hex.startsWith("fffe") && text.startsWith("\uFEFF")) return 2 * index;
  // A live view can stop before the last chunk. Check the original
  // bytes when the prefix alone cannot establish one unit per byte.
  if (
    text.length * 2 === hex.length ||
    (text.includes("�") && byteText(hex)?.length === hex.length / 2)
  )
    return index;
  return Buffer.byteLength(text.slice(0, index));
}

// In a flat record with one damaged field the replacement belongs to
// that field even when the fault was inside the spelling of its key.
export function decoderErrors(hex: string, text: string, value: Value) {
  if (!text.includes("�") || (!wide32(hex) && byteText(hex)?.length !== hex.length / 2)) return [];
  const paths: (string | number)[][] = [];
  if (text.startsWith("/*") && text.indexOf("*/") > text.lastIndexOf("�")) paths.push([]);
  else if (Array.isArray(value)) {
    for (const [i, item] of value.entries())
      if (typeof item === "string" && item.includes("�")) paths.push([i]);
  } else if (value !== null && typeof value === "object") {
    for (const [key, item] of Object.entries(value))
      if (key.includes("�") || (typeof item === "string" && item.includes("�"))) paths.push([key]);
  }
  if (paths.length !== 1 || /[\r\n]/u.test(text)) return undefined;
  return Array.from(text.matchAll(/�/gu), ({ index }) => index)
    .filter((index) => !wide32(hex) || byteOffset(hex, text, index) + 4 > hex.length / 2)
    .map((index) => ({
      index,
      line: 1,
      column: index + 1,
      context: text.slice(Math.max(0, index - 20), index + 20),
      refused: undefined,
      path: paths[0],
      valueIndex: 0,
    }));
}
