// SPDX-License-Identifier: Apache-2.0

// Check JSON spelling only where the consumer requires it; Number also accepts empty input and
// other numeric forms. This predicate does not define recovery or explicit conversion's vocabulary.
export const plainNumber = (text: string): boolean => {
  let at = text.charCodeAt(0) === 0x2d ? 1 : 0;
  const digits = (): number => {
    const start = at;
    while (at < text.length && text.charCodeAt(at) >= 0x30 && text.charCodeAt(at) <= 0x39) at++;
    return at - start;
  };
  const first = text.charCodeAt(at);
  if (first === 0x30) at++;
  else if (first >= 0x31 && first <= 0x39) digits();
  else return false;
  if (text.charCodeAt(at) === 0x2e) {
    at++;
    if (digits() === 0) return false;
  }
  if (text.charCodeAt(at) === 0x65 || text.charCodeAt(at) === 0x45) {
    at++;
    if (text.charCodeAt(at) === 0x2b || text.charCodeAt(at) === 0x2d) at++;
    if (digits() === 0) return false;
  }
  return at === text.length;
};
