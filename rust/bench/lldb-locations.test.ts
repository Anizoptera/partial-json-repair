import { expect, test } from "bun:test";

import { matchedFunctions } from "./lldb-locations";

// Lines copied from `breakpoint list` for the regex `Lines.*::next`, which matched std's
// `Lines::next` inside the bench's case builder as well as the crate's route.
const MIXED = [
  "Breakpoint 1: 16 locations.",
  "  1.1: where = rust-prior-art`{closure#0} + 32 at operation.rs:626:63, address = rust-prior-art[0x000000010016fe88], unresolved, hit count = 0 ",
  "  1.3: where = rust-prior-art`notate + 132 [inlined] next<core::str::iter::Lines> at enumerate.rs:80:27, address = rust-prior-art[0x00000001003666a8], unresolved",
  "  1.6: where = rust-prior-art`next<alloc::string::String, core::str::iter::Lines, rust_prior_art::jobs::shaped_cases::{closure_env#0}> + 32 at map.rs:107:19, address = x",
].join("\n");

// Two functions lldb names alike: std's `next` and the crate's, told apart only by their file.
const SAME_NAME = [
  "  1.1: where = rust-prior-art`next + 8 at operation.rs:600:5, address = x",
  "  1.2: where = rust-prior-art`next + 8 at iter.rs:676:12, address = y",
].join("\n");

const MONOMORPHS = [
  "Breakpoint 1: 2 locations.",
  "  1.1: where = rust-prior-art`descent4read<false> + 12 at descent.rs:40:5, address = x",
  "  1.2: where = rust-prior-art`descent4read<true> + 12 at descent.rs:40:5, address = y",
].join("\n");

// One function whose locations sit in inlined callees and macro expansions: each line's file is
// the callee's, but every location starts at the same function address (address minus offset).
const INLINED = [
  "Breakpoint 1: 3 locations.",
  "  1.1: where = rust-prior-art`feed + 24 at lines_route.rs:88:5, address = rust-prior-art[0x0000000100001018], unresolved",
  "  1.2: where = rust-prior-art`feed + 132 [inlined] map<u8> at option.rs:1100:29, address = rust-prior-art[0x0000000100001084], unresolved",
  "  1.3: where = rust-prior-art`feed + 200 at macros.rs:12:1, address = rust-prior-art[0x00000001000010c8], unresolved",
].join("\n");

test("locations of one function in inlined code count once", () => {
  expect(matchedFunctions(INLINED)).toEqual(["feed (lines_route.rs)"]);
});

test("locations in unrelated functions are reported as several", () => {
  expect(matchedFunctions(MIXED).length).toBe(3);
});

test("two functions sharing a short name are told apart by their file", () => {
  expect(matchedFunctions(SAME_NAME)).toEqual(["next (iter.rs)", "next (operation.rs)"]);
});

test("monomorphs of one function count once", () => {
  expect(matchedFunctions(MONOMORPHS)).toEqual(["descent4read (descent.rs)"]);
});

test("a single resolved location names its function", () => {
  expect(
    matchedFunctions(
      "Breakpoint 1: where = rust-prior-art`open_view + 4 at view.rs:9:1, address = x",
    ),
  ).toEqual(["open_view (view.rs)"]);
});

// `run_start` kept out of line in one monomorph and inlined into `first_span` in another: one function.
const INLINED_ELSEWHERE = [
  "  1.1: where = rust-prior-art`run_start<partial_json_repair::value::AzaJsonDocument> + 56 at operation.rs:261:32, address = rust-prior-art[0x00000001001f8d3c], unresolved",
  "  1.2: where = rust-prior-art`first_span + 88 [inlined] run_start<partial_json_repair::report::AzaJsonSpan> at operation.rs:261:32, address = rust-prior-art[0x000000010082b6bc], unresolved",
].join("\n");

test("a copy inlined into another function is the matched function", () => {
  expect(matchedFunctions(INLINED_ELSEWHERE, "operation::.*run_start$")).toEqual([
    "run_start (operation.rs)",
  ]);
  expect(matchedFunctions(INLINED_ELSEWHERE).length).toBe(2);
});
