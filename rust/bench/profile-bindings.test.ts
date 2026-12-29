// SPDX-License-Identifier: Apache-2.0
import { expect, test } from "bun:test";
import { profileBindings, compareBinding } from "./profile-bindings";

test("a second mode cannot hide a reassigned profile adapter", () => {
  const revision = (width: number) =>
    profileBindings(`
    const READ: Subject = Subject { run: parse::<${width}>, name: "shared" };
    const CALLS: &[Subject] = &[READ, Subject { name: "control", run: stable }];
    const OTHER: &[Subject] = &[Subject { name: "shared", run: getter }];
    fn profile(subject: &str) {
      let Some(run) = CALLS.iter().chain(OTHER).find(|s| s.name == subject) else { return };
    }
  `);
  const before = revision(1);
  const after = revision(2);
  expect(before.get("shared")).toBe("parse::<1>");
  expect(compareBinding(before.get("shared"), after.get("shared"))).toBe("changed");
  expect(compareBinding(before.get("control"), after.get("control"))).toBe("same");
  expect(compareBinding(undefined, after.get("shared"))).toBe("unknown");
  expect(compareBinding(before.get("shared"), undefined)).toBe("unknown");
});

test("a call spelled as Rust prints it is the call the source names", () => {
  expect(compareBinding("typed_struct::ours", "typed_struct :: ours")).toBe("same");
  expect(compareBinding("typed_struct::ours", "typed_struct :: ours_str")).toBe("changed");
});
