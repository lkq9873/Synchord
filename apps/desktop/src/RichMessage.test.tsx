import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { RichMessage } from "./RichMessage";

describe("RichMessage", () => {
  it("renders GFM structure, fenced diffs, and clickable workspace references", () => {
    const markdown = [
      "## Result",
      "",
      "Open apps/desktop/src/App.tsx:42 or `docs/STATUS.md#L7`.",
      "",
      "| File | State |",
      "| --- | --- |",
      "| App.tsx | changed |",
      "",
      "```diff",
      "+added",
      "-removed",
      "```",
    ].join("\n");

    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/home/person/projects/Synchord">{markdown}</RichMessage>,
    );

    expect(html).toContain("<h2>Result</h2>");
    expect(html).toContain("<table>");
    expect(html).toContain("class=\"file-reference\"");
    expect(html).toContain("class=\"file-reference inline-code\"");
    expect(html).toContain("rich-diff-block");
    expect(html).toContain("diff-line addition");
    expect(html).toContain("diff-line deletion");
  });

  it("routes fenced mermaid blocks to the specialized diagram viewer", () => {
    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/workspace">{"```mermaid\ngraph TD; A-->B;\n```"}</RichMessage>,
    );
    expect(html).toContain("rich-mermaid-block");
    expect(html).toContain("mermaid-preview");
    expect(html).toContain("graph TD; A--&gt;B;");
  });

  it("does not render raw HTML from agent output", () => {
    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/workspace">{"<script>alert('no')</script>"}</RichMessage>,
    );
    expect(html).not.toContain("<script>");
  });

  it("links only pages on the web; a path it cannot open is text", () => {
    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/home/person/projects/Synchord">{[
        "[run.py](/home/person/dispatch/run.py) [notes](docs/../NOTES.md) [settings](file:///etc/hosts)",
        "[script](javascript:alert(1)) [docs](https://example.invalid/docs) [mail](mailto:a@example.invalid)",
      ].join("\n\n")}</RichMessage>,
    );
    expect(html).toContain('<span class="inert-link" title="/home/person/dispatch/run.py">run.py</span>');
    expect(html).not.toContain('href="/home');
    expect(html).not.toContain('href="docs');
    expect(html).not.toContain('href="file:');
    expect(html).not.toContain("javascript:");
    expect(html).toContain('href="https://example.invalid/docs"');
    expect(html).toContain('href="mailto:a@example.invalid"');
  });

  it("does not fetch remote Markdown images without an explicit click", () => {
    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/workspace">{"![diagram](https://example.invalid/private.png?turn=1)"}</RichMessage>,
    );
    expect(html).not.toContain("<img");
    expect(html).toContain("href=\"https://example.invalid/private.png?turn=1\"");
    expect(html).toContain("diagram · open image");
  });

  it("does not turn indented or unfenced architecture blocks into one workspace path", () => {
    const architecture = [
      "Runtime:",
      "",
      "    [React] ⇄ [desktop host IPC] ⇄ [wsl.exe --exec agentd --stdio] ⇄ [native Agent protocol]",
      "                                            ├─ ACP ─ Copilot / Grok Build",
      "                                            └─ JSONL ─ Muse Code / Claude Code",
      "",
      "```",
      "[React] ⇄ apps/desktop/src ⇄ crates/agentd/src/main.rs",
      "```",
    ].join("\n");
    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/home/person/projects/Synchord">{architecture}</RichMessage>,
    );
    expect(html).toContain("wsl.exe --exec agentd --stdio");
    expect(html).not.toContain("file-reference");
  });

  it("keeps a single-line inline path with spaces clickable", () => {
    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/home/person/projects/Synchord">{"Open `docs/My Notes.md`."}</RichMessage>,
    );
    expect(html).toContain("file-reference inline-code");
    expect(html).toContain("docs/My Notes.md");
  });

  it("does not present protocol methods or filename shorthand as workspace files", () => {
    const markdown = [
      "Bidirectional JSON-RPC supports reverse approval.request.",
      "",
      "Core files: `domain.rs/api.rs/rpc.rs/transport.rs`.",
      "",
      "State: `$XDG_STATE_HOME/synchord/state.json`.",
      "",
      "Journals: `events/*.jsonl`.",
      "",
      "The concrete path `crates/synchord-protocol/src/domain.rs` remains available.",
    ].join("\n");
    const html = renderToStaticMarkup(
      <RichMessage onOpenReference={() => undefined} workspacePath="/home/person/projects/Synchord">{markdown}</RichMessage>,
    );
    expect(html).toContain("approval.request");
    expect(html).toContain("domain.rs/api.rs/rpc.rs/transport.rs");
    expect(html).toContain("$XDG_STATE_HOME/synchord/state.json");
    expect(html).toContain("events/*.jsonl");
    expect(html.match(/file-reference/g)).toHaveLength(1);
    expect(html).toContain("crates/synchord-protocol/src/domain.rs");
  });
});
