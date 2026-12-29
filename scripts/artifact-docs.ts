import { fromMarkdown } from "mdast-util-from-markdown";
import type { CompileContext } from "mdast-util-from-markdown";

export const NOT_COMPILED = "<!-- not-compiled -->";
/** Documents whose TypeScript blocks a reader copies; each must compile against the packed package. */
export const DOCUMENTED: readonly string[] = ["README.md", "docs/API.md"];
type MarkdownNode = Parameters<CompileContext["enter"]>[0];
type DocumentExample = {
  readonly line: number;
  readonly source: string;
  readonly compile: boolean;
};

export function readArtifactDocument(markdown: string): {
  examples: readonly DocumentExample[];
} {
  // Parse rendered code blocks so fenced examples cannot impersonate runnable TypeScript.
  const examples: DocumentExample[] = [];
  const lines = markdown.split("\n");
  const visit = (node: MarkdownNode): void => {
    if (node.type === "code" && (node.lang === "ts" || node.lang === "typescript")) {
      const line = node.position?.start.line;
      if (line === undefined) throw new Error("Markdown code block has no source position");
      examples.push({
        line: line + 1,
        source: node.value,
        compile: lines[line - 2] !== NOT_COMPILED,
      });
    }
    if ("children" in node) for (const child of node.children) visit(child);
  };
  visit(fromMarkdown(markdown));
  return { examples };
}
