import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { WorkspaceFilePreview } from "./WorkspaceFilePreview";
import { parseDelimitedTable, parseJsonValue, workspacePreviewKind } from "./workspacePreview";

describe("workspace previews", () => {
  it("classifies supported workspace preview formats case-insensitively", () => {
    expect(workspacePreviewKind("docs/README.MD")).toBe("markdown");
    expect(workspacePreviewKind("config/settings.json")).toBe("json");
    expect(workspacePreviewKind("assets/preview.WeBp")).toBe("image");
    expect(workspacePreviewKind("src/main.rs")).toBe("text");
    expect(workspacePreviewKind("data/table.CSV")).toBe("csv");
    expect(workspacePreviewKind("docs/flow.mmd")).toBe("mermaid");
    for (const path of ["paper.PDF", "notes.docx", "book.xlsm", "deck.pptx"]) expect(workspacePreviewKind(path)).toBe("document");
    // The binary formats before Office Open XML are not read.
    expect(workspacePreviewKind("old.doc")).toBe("text");
  });

  it("renders Markdown files and bounded image data", () => {
    const markdown = renderToStaticMarkup(
      <WorkspaceFilePreview
        file={{ path: "README.md", content: "# Preview", byteLen: 9, offsetBytes: 0, truncated: false }}
        onOpenReference={() => undefined}
        path="README.md"
        workspacePath="/workspace"
      />,
    );
    expect(markdown).toContain("<h1>Preview</h1>");

    const image = renderToStaticMarkup(
      <WorkspaceFilePreview
        image={{ path: "icon.png", mimeType: "image/png", dataBase64: "iVBORw0KGgo=", byteLen: 8 }}
        onOpenReference={() => undefined}
        path="icon.png"
        workspacePath="/workspace"
      />,
    );
    expect(image).toContain('src="data:image/png;base64,iVBORw0KGgo="');
  });

  it("keeps raw source and target highlighting for path:line references", () => {
    const html = renderToStaticMarkup(
      <WorkspaceFilePreview
        file={{ path: "README.md", content: "# Preview\nBody", byteLen: 14, offsetBytes: 0, startLine: 1, truncated: false }}
        line={2}
        onOpenReference={() => undefined}
        path="README.md"
        workspacePath="/workspace"
      />,
    );
    expect(html).not.toContain("<h1>");
    expect(html).toContain("file-target-line");
    expect(html).toContain("file-line-number");
    expect(html).toContain("Body");
  });

  it("renders a JSON tree and a bounded CSV table", () => {
    expect(parseJsonValue('{"enabled":true}')).toEqual({ value: { enabled: true }, valid: true });
    const json = renderToStaticMarkup(
      <WorkspaceFilePreview
        file={{ path: "settings.json", content: '{"enabled":true}', byteLen: 16, offsetBytes: 0, truncated: false }}
        onOpenReference={() => undefined}
        path="settings.json"
        workspacePath="/workspace"
      />,
    );
    expect(json).toContain("json-tree");
    expect(json).toContain("enabled");

    const table = parseDelimitedTable("name,count\nalpha,1\nbeta,2\n", "rows.csv");
    expect(table.headers).toEqual(["name", "count"]);
    expect(table.rows).toEqual([["alpha", "1"], ["beta", "2"]]);
    const csv = renderToStaticMarkup(
      <WorkspaceFilePreview
        file={{ path: "rows.csv", content: "name,count\nalpha,1\n", byteLen: 18, offsetBytes: 0, truncated: false }}
        onOpenReference={() => undefined}
        path="rows.csv"
        workspacePath="/workspace"
      />,
    );
    expect(csv).toContain("csv-table");
    expect(csv).toContain("alpha");
  });
});
