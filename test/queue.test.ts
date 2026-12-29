// SPDX-License-Identifier: Apache-2.0

import { expect, it } from "vitest";
import { queueItems, queueReport } from "../scripts/queue";

// Git needs the whole list. The session needs the next unfinished job even after
// a closed item, a paragraph break or a nested checklist.
it("keeps commit labels and shows only outstanding work in order", () => {
  const plan = [
    "**THE QUEUE** ranks the work.",
    "",
    "0. [x] a fixed defect",
    "0b. an inserted capability",
    "1. the first job",
    "   - [x] old work",
    "   - [ ] a sub-task",
    "   - [ ] later work",
    "     - [x] a nested note",
    "",
    "2. the second job",
    "",
    "**NEXT SECTION**",
    "3. not a queue item",
  ].join("\n");
  const items = queueItems(plan);
  expect(items.map((item) => item.label)).toEqual(["0", "0b", "1", "2"]);
  const banner = queueReport(items);
  expect(banner).toMatch(/inserted capability.*first job.*a sub-task.*second job/su);
  expect(banner).not.toMatch(/fixed defect|old work|later work/u);
});
