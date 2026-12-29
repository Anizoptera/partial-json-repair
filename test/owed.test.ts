// SPDX-License-Identifier: Apache-2.0
// test-scope: private-modules
import { describe, expect, test } from "vitest";

import { comparisonNotice, countedPaths, fullComparison, rustCode } from "../scripts/owed";

test("only a committed full before/after count covers crate changes", () => {
  expect(fullComparison(true, [], [])).toBe(true);
  expect(fullComparison(true, [], ["all", "HEAD~2", "--extended", "--floors"])).toBe(true);
  expect(fullComparison(false, [], [])).toBe(false);
  expect(fullComparison(true, ["ours:dirty/32768"], [])).toBe(false);
  for (const flag of [
    "--abs",
    "--lean",
    "--coexist",
    "--check",
    "--units",
    "--kinds",
    "--cached",
    "--cached=HEAD",
  ]) {
    expect(fullComparison(true, [], [flag]), flag).toBe(false);
  }
});

test("a measured range can still need review after the final crate commit", () => {
  const base = "1".repeat(40);
  const at = "2".repeat(40);
  expect(comparisonNotice(at, base, "pass")).toEqual([]);
  for (const status of ["failed", "cycles"]) {
    const [line] = comparisonNotice(at, base, status);
    expect(line).toContain(status);
    expect(line).toContain(`--cached=${at.slice(0, 10)} ${base.slice(0, 10)}`);
  }
  expect(comparisonNotice(at, "", "")[0]).toContain("unknown");
});

describe("rustCode: what an instruction count can see of a Rust source", () => {
  test("comments, doc comments and layout are invisible", () => {
    const a = "/// doc\nfn f() -> u8 { // note\n    1 /* inner /* nested */ */ }\n";
    const b = "/// other doc\n//! crate doc\nfn f()\n  -> u8 { 1 }";
    expect(rustCode(a)).toBe(rustCode(b));
  });

  test("a changed expression is code", () => {
    expect(rustCode("fn f() -> u8 { 1 }")).not.toBe(rustCode("fn f() -> u8 { 2 }"));
  });

  test("comment markers inside literals are code", () => {
    const plain =
      'const S: &str = "a // b"; const R: &str = r#"x /* y */"#; const C: char = \'/\';';
    const changed =
      'const S: &str = "a // c"; const R: &str = r#"x /* z */"#; const C: char = \'/\';';
    expect(rustCode(plain)).not.toBe(rustCode(changed));
    expect(rustCode(plain)).toContain("a // b");
  });

  test("a lifetime does not open a char literal", () => {
    const a = "fn f<'a>(x: &'a str) -> &'a str { x } // tail";
    expect(rustCode(a)).toBe(rustCode("fn f<'a>(x: &'a str) -> &'a str { x }"));
  });

  test("a raw byte string is one literal", () => {
    const a = 'const B: &[u8] = br#"a " // b"#;';
    expect(rustCode(a)).toContain('br#"a " // b"#');
    expect(rustCode(a)).not.toBe(rustCode('const B: &[u8] = br#"a " // c"#;'));
  });

  test("an escaped quote stays inside its string", () => {
    expect(rustCode('let s = "a\\" // not a comment";')).toContain("// not a comment");
  });
});

describe("countedPaths: the crate code an instruction count compiles", () => {
  test("follows the bench's path dependencies and leaves out crates it never builds", () => {
    const paths = countedPaths();
    expect(paths).toContain("rust/crates/partial-json-repair/src");
    expect(paths).toContain("rust/crates/sonic-simd/src");
    expect(paths.some((p) => p.startsWith("rust/crates/conformance"))).toBe(false);
    expect(paths.some((p) => p.includes("/tests"))).toBe(false);
  });
});
