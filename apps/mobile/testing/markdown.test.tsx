import { describe, expect, it } from "vitest";
import { parseInline, parseMarkdown, type Block, type Inline } from "../src/ui/markdown";

const plain = (nodes: Inline[]): string => nodes.map((node) => node.kind === "text" || node.kind === "code" ? node.text : plain(node.children)).join("");

describe("the Markdown an Agent writes, read into native blocks", () => {
  it("keeps paragraphs apart and the Agent's own line breaks inside one", () => {
    const blocks = parseMarkdown("第一段第一行\n第一段第二行\n\n第二段");
    expect(blocks.map((block) => block.kind)).toEqual(["paragraph", "paragraph"]);
    expect(plain((blocks[0] as Extract<Block, { kind: "paragraph" }>).inline)).toBe("第一段第一行\n第一段第二行");
  });
  it("reads headings, rules and fenced code without touching the code", () => {
    const blocks = parseMarkdown("## 修复方案\n\n---\n```ts\nconst a = `x`; // **not bold**\n\n  indented\n```\nafter");
    expect(blocks[0]).toMatchObject({ kind: "heading", level: 2 });
    expect(blocks[1]).toEqual({ kind: "rule" });
    expect(blocks[2]).toEqual({ kind: "code", lang: "ts", text: "const a = `x`; // **not bold**\n\n  indented" });
    expect(blocks[3]).toMatchObject({ kind: "paragraph" });
  });
  // Antigravity's plans write GitHub's alerts; the marker is the quote's kind, not its text (the desktop's markdownAlerts.ts).
  it("reads a GitHub alert's marker as the quote's kind", () => {
    const [quote] = parseMarkdown("> [!IMPORTANT]\n> Back up the database first.") as Array<Extract<Block, { kind: "quote" }>>;
    expect(quote.alert).toBe("important");
    expect(plain((quote.blocks[0] as Extract<Block, { kind: "paragraph" }>).inline)).toBe("Back up the database first.");
    expect((parseMarkdown("> [!note] Same line") as Array<Extract<Block, { kind: "quote" }>>)[0]).toMatchObject({ alert: "note" });
    expect((parseMarkdown("> just a quote") as Array<Extract<Block, { kind: "quote" }>>)[0].alert).toBeUndefined();
  });
  it("closes an unterminated fence at the end instead of losing the text", () => {
    expect(parseMarkdown("```\nopen")).toEqual([{ kind: "code", lang: "", text: "open" }]);
  });
  it("nests lists by indentation, numbers ordered ones from their start, and reads task boxes", () => {
    const [list] = parseMarkdown("3. 重连时作废旧票据\n4. 补一个回归测试\n   - `reconnect.test.ts`\n   - [x] 已完成\n   - [ ] 未完成\n5. 发布") as Array<Extract<Block, { kind: "list" }>>;
    expect(list).toMatchObject({ kind: "list", ordered: true, start: 3 });
    expect(list.items).toHaveLength(3);
    const nested = list.items[1].blocks[1] as Extract<Block, { kind: "list" }>;
    expect(nested).toMatchObject({ kind: "list", ordered: false });
    expect(nested.items.map((item) => item.checked)).toEqual([undefined, true, false]);
    expect(plain((nested.items[1].blocks[0] as Extract<Block, { kind: "paragraph" }>).inline)).toBe("已完成");
  });
  it("keeps a loose list together across blank lines and ends it at a new paragraph", () => {
    const blocks = parseMarkdown("- one\n\n- two\n\nAfter the list");
    expect(blocks.map((block) => block.kind)).toEqual(["list", "paragraph"]);
    expect((blocks[0] as Extract<Block, { kind: "list" }>).items).toHaveLength(2);
  });
  it("reads quotes and GFM tables with alignment and escaped pipes", () => {
    const blocks = parseMarkdown("> 引用\n> 第二行\n\n| 名称 | 值 |\n|:---|---:|\n| a \\| b | 1 |\n| c |");
    expect(blocks[0]).toMatchObject({ kind: "quote" });
    const table = blocks[1] as Extract<Block, { kind: "table" }>;
    expect(table.align).toEqual(["left", "right"]);
    expect(plain(table.rows[0][0])).toBe("a | b");
    expect(table.rows[1].map(plain)).toEqual(["c", ""]);
  });
  it("reads inline code, strong, emphasis, strikethrough and links", () => {
    const nodes = parseInline("用 `npm test` 跑，**重连后旧票据**仍被 *使用*，~~已修~~，见 [文档](https://example.com/a_(b)) 和 https://x.dev/p。");
    expect(nodes.map((node) => node.kind)).toEqual(["text", "code", "text", "strong", "text", "em", "text", "strike", "text", "link", "text", "link", "text"]);
    expect(nodes[9]).toMatchObject({ kind: "link", href: "https://example.com/a_(b)" });
    // A URL followed by Chinese punctuation stops before it.
    expect(nodes[11]).toMatchObject({ kind: "link", href: "https://x.dev/p" });
  });
  it("leaves snake_case, lone asterisks and escapes as text", () => {
    expect(parseInline("snake_case_name and 2 * 3 * 4")).toEqual([{ kind: "text", text: "snake_case_name and 2 * 3 * 4" }]);
    expect(parseInline("\\*not em\\*")).toEqual([{ kind: "text", text: "*not em*" }]);
  });
  it("does not let code spans hide a closing delimiter or a link", () => {
    expect(parseInline("**a `**` b**")).toMatchObject([{ kind: "strong" }]);
    expect(parseInline("[x `]` y](https://e.com)")).toMatchObject([{ kind: "link", href: "https://e.com" }]);
  });
});
