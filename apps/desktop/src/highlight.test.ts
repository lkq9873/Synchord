import { describe, expect, it } from "vitest";

import { highlightCode, highlightLines, languageForPath } from "./highlight";

describe("highlight", () => {
  it("colours a known language and leaves an unknown one plain", () => {
    expect(highlightCode("fn main() {}", "rust")).toContain('class="hljs-keyword"');
    expect(highlightCode("fn main() {}", "rs")).toContain('class="hljs-keyword"');
    expect(highlightCode("anything", "cobol")).toBeUndefined();
    expect(highlightCode("anything", undefined)).toBeUndefined();
  });

  it("never passes markup from the code through", () => {
    const html = highlightCode('<script>alert("x")</script>', "html") ?? "";
    expect(html).not.toContain("<script>");
    expect(html).toContain("&lt;");
  });

  it("splits into one balanced fragment per line, keeping a comment's colour across lines", () => {
    const source = "const a = 1;\n/* one\ntwo */\nconst b = 2;";
    const lines = highlightLines(source, "typescript") ?? [];
    expect(lines).toHaveLength(4);
    expect(lines[2]).toMatch(/^<span class="hljs-comment">two \*\/<\/span>/);
    for (const line of lines) {
      expect((line.match(/<span/g) ?? []).length).toBe((line.match(/<\/span>/g) ?? []).length);
    }
  });

  it("gives up on input too large to highlight without stalling", () => {
    expect(highlightLines("x\n".repeat(6_000), "python")).toBeUndefined();
    expect(highlightCode("x".repeat(250_000), "python")).toBeUndefined();
  });

  it("picks the language from a file name", () => {
    expect(languageForPath("apps/desktop/src/App.tsx")).toBe("tsx");
    expect(languageForPath("/w/crates/agentd/src/main.rs")).toBe("rs");
    expect(languageForPath("Cargo.toml")).toBe("toml");
    expect(languageForPath("docker/Dockerfile")).toBe("dockerfile");
    expect(languageForPath("notes.txt")).toBeUndefined();
    expect(languageForPath(".gitignore")).toBeUndefined();
  });
});
