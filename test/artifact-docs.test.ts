import { expect, it } from "vitest";
import { readArtifactDocument } from "../scripts/artifact-docs";

it("extracts actual TypeScript blocks with source lines and explicit compilation exclusions", () => {
  const markdown = [
    "````md",
    "```ts",
    "not an example",
    "```",
    "````",
    "",
    "~~~ts",
    "const first: number = 1;",
    "~~~",
    "",
    "<!-- not-compiled -->",
    "```typescript",
    "type Sketch =",
    "```",
    "",
    "> ```ts",
    "> const nested: number = 2;",
    "> ```",
  ].join("\n");
  expect(readArtifactDocument(markdown).examples).toEqual([
    { line: 8, source: "const first: number = 1;", compile: true },
    { line: 13, source: "type Sketch =", compile: false },
    { line: 17, source: "const nested: number = 2;", compile: true },
  ]);
});
