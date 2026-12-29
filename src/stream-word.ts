// SPDX-License-Identifier: Apache-2.0

import { IS_WS, isExtraWhitespace } from "./chars";
import { mayBecomeLiteral } from "./literal";
import type { LexicalWindow, WordState } from "./lexical-window";

// Trailing layout can be arbitrarily long while the recovered literal stays small. Keep its
// spelling only while it can still name a literal; interior discarded layout makes prose lost.
export class WordContinuation {
  private candidate: string | undefined = "";
  private space = false;

  constructor(
    readonly start: number,
    prefix: string | null,
  ) {
    if (prefix === null) this.candidate = undefined;
    else this.append(prefix);
  }

  append(text: string): void {
    for (let i = 0; i < text.length && this.candidate !== undefined; i++) {
      const c = text.charCodeAt(i);
      if ((c < 128 && IS_WS[c] === 1) || isExtraWhitespace(c)) this.space = true;
      else if (this.space) this.candidate = undefined;
      else {
        const next = this.candidate + text.charAt(i);
        this.candidate = mayBecomeLiteral(next) ? next : undefined;
      }
    }
  }

  drain(window: LexicalWindow, state: WordState, from: number): number {
    this.append(window.text.slice(from, window.cursor));
    state.mark ??= window.mark(state.start - window.base);
    if (window.cursor > from) state.prevChar = window.text.charCodeAt(window.cursor - 1);
    state.parts = null;
    state.next = window.absolute(window.cursor);
    return state.next - state.start;
  }

  get value(): string | undefined {
    return this.candidate;
  }

  get hasTrailingLayout(): boolean {
    return this.space;
  }
}
