// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { ConfigImportDialog, importSource } from "./ConfigImportDialog";
import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it("reads the source typed after /import, in the Agent's own words", () => {
  expect(importSource("claude", "codex")).toBe("codex");
  expect(importSource("claude", " Gemini CLI ")).toBe("gemini");
  expect(importSource("claude", "claude")).toBeUndefined();
  expect(importSource("muse", "claude")).toBe("claude_code");
  expect(importSource("muse", "Codex")).toBe("codex");
  expect(importSource("muse", "cursor")).toBeUndefined();
});

it("shows Claude Code's own preview, and imports only on its confirmation", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method: string) => {
    if (method === "session.claudeImport.preview") return { text: "Dry run — would import 2 items:\n- MCP server fixture\n- CLAUDE.md", confirmation: "digest-1" };
    if (method === "session.claudeImport.run") return { text: "Imported 2 items:" };
    throw new Error(method);
  });
  render(<LocaleProvider locale="en"><ConfigImportDialog agent="claude" agentName="Claude Code" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  const confirm = screen.getByRole("button", { name: "Import" });
  expect(confirm.hasAttribute("disabled")).toBe(true);
  await act(async () => { fireEvent.click(screen.getByRole("radio", { name: "Codex" })); });
  expect(await screen.findByText(/Dry run — would import 2 items/)).toBeTruthy();
  expect(callAgentd).toHaveBeenCalledWith("session.claudeImport.preview", { sessionId: "s1", source: "codex" });
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Import" })); });
  expect(callAgentd).toHaveBeenLastCalledWith("session.claudeImport.run", { sessionId: "s1", source: "codex", confirmation: "digest-1", confirmed: true });
  expect((await screen.findByRole("status")).textContent).toContain("Imported 2 items:");
});

it("lists every item Muse Code's copy would write, says how many more, and what it left", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method: string) => {
    if (method === "session.museImport.preview") return { empty: false, message: "Found Claude Code settings to copy:", items: [{ kind: "mcp", name: "fixture" }, { kind: "instructions", name: "AGENTS.md" }],
      itemsOmitted: 3, warnings: [], note: "Nothing Muse Code already has is replaced." };
    if (method === "session.museImport.run") return { wroteSettings: true, wroteAgents: false, message: "Copied 1 MCP server.", skipped: ["AGENTS.md (Muse Code already has one)"] };
    throw new Error(method);
  });
  render(<LocaleProvider locale="en"><ConfigImportDialog agent="muse" agentName="Muse Code" initialSource="claude_code" onClose={vi.fn()} sessionId="m1" /></LocaleProvider>);
  expect(await screen.findByText("fixture")).toBeTruthy();
  expect(screen.getByText("and 3 more not listed")).toBeTruthy();
  expect(screen.getByText("Nothing Muse Code already has is replaced.")).toBeTruthy();
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Import" })); });
  expect(callAgentd).toHaveBeenLastCalledWith("session.museImport.run", { sessionId: "m1", source: "claude_code", confirmed: true });
  const done = await screen.findByRole("status");
  expect(done.textContent).toContain("Copied 1 MCP server.");
  expect(done.textContent).toContain("AGENTS.md (Muse Code already has one)");
});

it("offers nothing to import where the preview finds nothing", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ text: "Dry run — nothing to import." });
  render(<LocaleProvider locale="en"><ConfigImportDialog agent="claude" agentName="Claude Code" initialSource="cursor" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  expect(await screen.findByText("Nothing here can be imported.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Import" }).hasAttribute("disabled")).toBe(true);
});

// Grok Build's /import-claude, which Synchord copies (session.grokImport.*, acp_session/grok_import.rs).
const GROK_NOTE = "This is Synchord's copy of the documented pieces of /import-claude. That slash command was not driven on Grok Build 1.0.89: it is a terminal modal, and a session without an account does not start. The copy reads ~/.claude/settings.json and settings.local.json, plus rule and skill names. It writes the user config.toml and .grok/hooks/imported-from-claude.json. It does not write Grok Build's import marker, so enabledPlugins and .mcp.json compatibility stay as they are. extra_skill_dirs does not inject skills. extra_rule_dirs plus compat.claude.rules can load the same rules twice.";
const GROK_RULES = "extra_rule_dirs loads every .md file directly in that directory in every project, including while compat.claude.rules stays on, so those rules can be loaded twice. This copy does not turn that compatibility off.";

it("reads Claude Code's settings for Grok Build at once, names each item and what will not be copied, and says what it wrote", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method: string) => {
    if (method === "session.grokImport.preview") return { empty: false, message: "Found Claude settings to import:", note: GROK_NOTE,
      items: [{ kind: "env", name: "ANTHROPIC_MODEL" }, { kind: "permission", name: "allow Bash(npm run test:*)" }, { kind: "permission", name: "deny Read(./.env)" }, { kind: "mcp", name: "fixture" }, { kind: "rule", name: "style.md" }],
      warnings: [
        "3 more items not listed above (2 permission rules, 1 hook) will still be imported if you confirm.",
        "Skipped 2 Claude permission rules that Grok Build 1.0.89 does not recognize (for example `WebFetch(domain:*)`); they will not be imported.",
        GROK_RULES,
      ] };
    if (method === "session.grokImport.run") return { wroteConfig: true, wroteHooks: true, message: "Wrote imported settings to config.toml. Wrote imported hooks to .grok/hooks/imported-from-claude.json",
      skipped: ["settings.local.json was not read.", "[permission] ask was not an array, so those rules were not imported."] };
    throw new Error(method);
  });
  render(<LocaleProvider locale="zh-Hans"><ConfigImportDialog agent="grok" agentName="Grok Build" onClose={vi.fn()} sessionId="g1" /></LocaleProvider>);
  // The one place it reads from is chosen already, and read.
  expect((screen.getByRole("radio", { name: "Claude Code" }) as HTMLInputElement).checked).toBe(true);
  expect(await screen.findByText("找到可以导入的 Claude 设置：")).toBeTruthy();
  expect(callAgentd).toHaveBeenCalledWith("session.grokImport.preview", { sessionId: "g1" });
  const items = screen.getAllByRole("listitem").map((item) => item.textContent);
  expect(items).toEqual(["环境变量 ANTHROPIC_MODEL", "权限规则 · 允许 Bash(npm run test:*)", "权限规则 · 拒绝 Read(./.env)", "MCP 服务器 fixture", "规则文件 style.md"]);
  expect(screen.getByText("导入会写入 Grok Build 的用户 config.toml，钩子写入 hooks/imported-from-claude.json；config.toml 中已有内容保持不变。配置值也会一并复制，此处仅列出名称。")).toBeTruthy();
  expect(screen.getByText("另外还有 3 项没有列在上面（2 条权限规则、1 个钩子），确认后也会导入。")).toBeTruthy();
  expect(screen.getByText("已跳过 2 条 Grok Build 1.0.89 无法识别的 Claude 权限规则（例如 `WebFetch(domain:*)`），不会导入。")).toBeTruthy();
  expect(screen.getByText(/^extra_rule_dirs 会在每个项目里加载/)).toBeTruthy();
  expect(screen.getByText(/^这是 Synchord 按文档复刻的 \/import-claude/)).toBeTruthy();

  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "导入" })); });
  expect(callAgentd).toHaveBeenLastCalledWith("session.grokImport.run", { sessionId: "g1", confirmed: true });
  const done = await screen.findByRole("status");
  expect(done.textContent).toContain("已写入 Grok Build 的用户 config.toml。");
  expect(done.textContent).toContain("已将钩子写入 Grok Build 的 hooks/imported-from-claude.json。");
  expect(done.textContent).toContain("Grok Build 将在下次启动时读取；进行中的对话仍使用启动时的配置。");
  expect(done.textContent).toContain("未导入：");
  expect(done.textContent).toContain("没能读取 settings.local.json。");
  expect(done.textContent).toContain("[permission] ask 不是数组，这些规则没有导入。");
});

it("offers nothing to copy into Grok Build where Claude Code has no settings, and says a second copy found them there already", async () => {
  vi.mocked(callAgentd).mockResolvedValueOnce({ empty: true, message: "No Claude settings found to import.", items: [], warnings: [], note: GROK_NOTE });
  render(<LocaleProvider locale="en"><ConfigImportDialog agent="grok" agentName="Grok Build" onClose={vi.fn()} sessionId="g1" /></LocaleProvider>);
  expect(await screen.findByText("No Claude settings found to import.")).toBeTruthy();
  expect(screen.getByText("Nothing here can be imported.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Import" }).hasAttribute("disabled")).toBe(true);
  cleanup();

  vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.grokImport.preview"
    ? { empty: false, message: "Found Claude settings to import:", items: [{ kind: "mcp", name: "fixture" }], warnings: [], note: GROK_NOTE }
    : { wroteConfig: false, wroteHooks: false, message: "Claude settings were already imported.", skipped: [] });
  render(<LocaleProvider locale="ja"><ConfigImportDialog agent="grok" agentName="Grok Build" onClose={vi.fn()} sessionId="g1" /></LocaleProvider>);
  await screen.findByText("fixture");
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "取り込む" })); });
  expect((await screen.findByRole("status")).textContent).toBe("Claude の設定はすでに取り込まれています。");
});

// What Muse Code's copy keeps switched off, and leaves for Muse to read as it stands, in the reader's words.
it("says in the reader's language what Muse Code's copy keeps off and leaves where it is", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method: string) => {
    if (method === "session.museImport.preview") return { empty: false, message: "Found Codex settings to copy:", items: [{ kind: "mcp", name: "github" }], itemsOmitted: 0,
      warnings: ["MCP server github is switched off in Codex and is copied still switched off."], note: "Nothing Muse Code already has is replaced." };
    if (method === "session.museImport.run") return { wroteSettings: true, wroteAgents: false, message: "Copied 1 MCP server.", skipped: ["Codex's instruction file is read by Muse Code as it stands, so it was not copied."] };
    throw new Error(method);
  });
  render(<LocaleProvider locale="zh-Hans"><ConfigImportDialog agent="muse" agentName="Muse Code" initialSource="codex" onClose={vi.fn()} sessionId="m1" /></LocaleProvider>);
  expect(await screen.findByText("MCP 服务器 github 在 Codex 中已关闭，复制后仍保持关闭。")).toBeTruthy();
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "导入" })); });
  expect((await screen.findByRole("status")).textContent).toContain("Muse Code 会直接读 Codex 的说明文件，所以没有复制。");
});
