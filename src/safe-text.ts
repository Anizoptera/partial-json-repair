// SPDX-License-Identifier: Apache-2.0

import type { AzaJsonSafeTextFeature } from "./types";

/**
 * What the readers call on a feature they were given. Carried by the imported value, so a caller
 * who never imports `safeText` ships neither loop (HLD D5).
 */
export type SafeTextImplementation = AzaJsonSafeTextFeature & {
  /** `text` with every unit below removed (a lone surrogate replaced), or `text` itself. */
  readonly clean: (text: string) => string;
  /** Whether `text` holds such a unit, or an escape that can decode into one: the native-route gate. */
  readonly risky: (text: string) => boolean;
};

const REPLACEMENT = 0xfffd;

/**
 * Units that hide or forge what a reader sees: C0 controls but tab and line breaks, DEL and C1
 * controls, soft hyphen, zero-width spaces and joiners with the directional marks, bidirectional
 * overrides and isolates, the word joiner and invisible operators, and the byte order mark. Lone
 * surrogates are judged by pairing, in `clean`.
 */
const hides = (c: number): boolean =>
  c < 0x20
    ? c !== 0x09 && c !== 0x0a && c !== 0x0d
    : c >= 0x7f &&
      (c <= 0x9f ||
        c === 0xad ||
        (c >= 0x20_0b && c <= 0x20_0f) ||
        (c >= 0x20_2a && c <= 0x20_2e) ||
        // U+2065 belongs to neither range. Dropping it would merge distinct keys.
        (c >= 0x20_60 && c <= 0x20_64) ||
        (c >= 0x20_66 && c <= 0x20_69) ||
        c === 0xfe_ff);

const isHigh = (c: number): boolean => c >= 0xd8_00 && c <= 0xdb_ff;
const isLow = (c: number): boolean => c >= 0xdc_00 && c <= 0xdf_ff;

function clean(text: string): string {
  let i = 0;
  // Most strings hold none: find the first unit to change before building anything.
  for (; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c < 0x20 || (c >= 0x7f && c < 0xd8_00) || c >= 0xfe_ff) {
      if (hides(c)) break;
    } else if (c >= 0xd8_00 && c <= 0xdf_ff) {
      if (isHigh(c) && isLow(text.charCodeAt(i + 1))) i++;
      else break;
    }
  }
  if (i === text.length) return text;
  let out = text.slice(0, i);
  let from = i;
  for (; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (isHigh(c) && isLow(text.charCodeAt(i + 1))) {
      i++;
      continue;
    }
    // A lone surrogate keeps its place as U+FFFD, so the text around it is not joined; every other
    // unit here is invisible or a control, so dropping it changes no visible character.
    const lone = isHigh(c) || isLow(c);
    if (!lone && !hides(c)) continue;
    out += text.slice(from, i);
    if (lone) out += String.fromCharCode(REPLACEMENT);
    from = i + 1;
  }
  return out + text.slice(from);
}

const LOWER_U = 0x75;

function risky(text: string): boolean {
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === 0x5c) {
      // `\u` may spell any unit, JSON's `\b` and `\f` and JavaScript's `\x`, `\v` and octal digits
      // spell controls: each could decode into a filtered unit, so the gate sends the text to the
      // readers, which clean it.
      const e = text.charCodeAt(i + 1);
      if (
        e === LOWER_U ||
        e === 0x62 ||
        e === 0x66 ||
        e === 0x78 ||
        e === 0x76 ||
        (e >= 0x30 && e <= 0x37)
      )
        return true;
      i++;
      continue;
    }
    if (c < 0x20 || c >= 0x7f) {
      if (hides(c)) return true;
      if (c >= 0xd8_00 && c <= 0xdf_ff) {
        if (!isHigh(c) || !isLow(text.charCodeAt(i + 1))) return true;
        i++;
      }
    }
  }
  return false;
}

const feature = (): SafeTextImplementation => Object.freeze({ feature: "safeText", clean, risky });

/**
 * For text from an untrusted source: every decoded key and string loses the units that hide or forge
 * content (controls but tab and line breaks, bidirectional overrides and isolates, zero-width and
 * other invisible formatting), and a lone surrogate becomes U+FFFD, each change reported as
 * `unsafe-text` with its path. Opt-in, because the check costs a pass over input the built-in
 * parser otherwise reads without visiting each character.
 */
export const safeText: AzaJsonSafeTextFeature = /* @__PURE__ */ feature();
