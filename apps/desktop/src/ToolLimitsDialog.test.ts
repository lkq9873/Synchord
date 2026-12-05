import { describe, expect, it } from "vitest";

import { CLAUDE_BUILTIN_TOOLS, claudeToolList, deniedNames, deniedNamesValid, needsSandbox, startsSandboxed, takesToolLimits, toolLimitCount, toolLimitWords } from "./ToolLimitsDialog";
import { uiTextFor } from "./i18n";

const en = uiTextFor("en").toolLimits;
const zh = uiTextFor("zh-Hans").toolLimits;

describe("the tools a new conversation is limited to", () => {
  it("are offered for the Agents whose service takes them", () => {
    expect((["codex", "claude", "antigravity", "grok", "muse"] as const).filter(takesToolLimits)).toEqual(["codex", "claude", "grok", "muse"]);
  });

  it("are still said of an earlier conversation started without file writes or commands, and nothing else of one its service refuses", () => {
    for (const agent of ["antigravity", "muse"] as const) {
      expect(toolLimitCount(agent, { disableWrite: true, disableShell: true })).toBe(2);
      expect(toolLimitWords(agent, { disableWrite: true, disableShell: true }, en)).toEqual(["No file writes", "No commands"]);
      expect(toolLimitWords(agent, { disableShell: true }, zh)).toEqual(["不能运行命令"]);
    }
    expect(toolLimitWords("antigravity", { disableWebTools: true, disallowTools: ["run_command"] }, en)).toEqual([]);
    // Nothing of it needs a sandbox: every permission mode takes both.
    expect(needsSandbox({ disableWrite: true, disableShell: true })).toBe(false);
  });

  it("lists Claude Code's built-in tools once each, within what the service takes", () => {
    expect(new Set(CLAUDE_BUILTIN_TOOLS).size).toBe(CLAUDE_BUILTIN_TOOLS.length);
    expect(CLAUDE_BUILTIN_TOOLS.length).toBeLessThanOrEqual(64);
  });

  it("counts and names each limit, the shorter of Claude Code's two lists", () => {
    expect(toolLimitCount("codex", undefined)).toBe(0);
    expect(toolLimitWords("codex", { webSearchMode: "cached" }, en)).toEqual(["Web search: Cached only"]);
    expect(toolLimitCount("grok", { disableSubagents: true })).toBe(1);
    expect(toolLimitCount("muse", { disableWrite: true, disableShell: true, sandboxNetwork: "proxy-only" })).toBe(3);
    expect(toolLimitWords("muse", { disableWrite: true, sandboxNetwork: "proxy-only" }, zh)).toEqual(["不能写文件", "沙箱网络：仅走代理"]);
    expect(toolLimitCount("claude", { allowTools: ["Read", "Edit"], disallowTools: ["mcp__*"] })).toBe(CLAUDE_BUILTIN_TOOLS.length - 2 + 1);
    expect(toolLimitWords("claude", { allowTools: ["Edit", "Read"] }, en)).toEqual(["Only Read, Edit"]);
    expect(toolLimitWords("claude", { allowTools: CLAUDE_BUILTIN_TOOLS.filter((tool) => tool !== "Bash") }, zh)).toEqual(["不含 Bash"]);
    expect(toolLimitWords("claude", { allowTools: [], disallowTools: ["mcp__*"] }, en)).toEqual(["No built-in tools", "Denied: mcp__*"]);
  });

  it("takes Claude Code's tools as its version reports them: known ones in their order, new ones after, missing ones out", () => {
    expect(claudeToolList(undefined)).toBe(CLAUDE_BUILTIN_TOOLS);
    expect(claudeToolList({ tools: [], unavailable: "Claude Code did not report its version, so its built-in tools were not measured" })).toBe(CLAUDE_BUILTIN_TOOLS);
    const measured = claudeToolList({ version: "2.1.330 (Claude Code)", tools: ["Task", "Glob", "Bash", "Read", "Grep", "Glob"] });
    expect(measured).toEqual(["Read", "Bash", "Task", "Glob", "Grep"]);
    // The count and the words read the same list.
    expect(toolLimitCount("claude", { allowTools: ["Read"] }, measured)).toBe(4);
    expect(toolLimitWords("claude", { allowTools: ["Read", "Bash", "Task", "Glob"] }, en, measured)).toEqual(["Without Grep"]);
  });

  it("takes the denied names the service takes, and nothing else", () => {
    expect(deniedNames(" mcp__*，mcp__github__*  Bash,,mcp__* ")).toEqual(["mcp__*", "mcp__github__*", "Bash"]);
    expect(deniedNamesValid(["mcp__*", "mcp__github__create_issue", "WebFetch", "a.b:c-d"])).toBe(true);
    expect(deniedNamesValid(["Bash(git:*)"])).toBe(false);
    expect(deniedNamesValid(["-x"])).toBe(false);
    expect(deniedNamesValid(["x".repeat(128)])).toBe(true);
    expect(deniedNamesValid(["x".repeat(129)])).toBe(false);
    expect(deniedNamesValid(Array.from({ length: 65 }, (_, index) => `tool${index}`))).toBe(false);
  });

  it("needs a sandbox for Codex's cached search and Muse Code's network, as the service does", () => {
    expect(needsSandbox({ webSearchMode: "cached" })).toBe(true);
    expect(needsSandbox({ webSearchMode: "live" })).toBe(false);
    expect(needsSandbox({ sandboxNetwork: "enabled" })).toBe(true);
    expect(needsSandbox(undefined)).toBe(false);
    // No mode named is the Agent's default, full access.
    expect(startsSandboxed("codex", undefined)).toBe(false);
    expect(startsSandboxed("codex", "agent-full-access")).toBe(false);
    expect(startsSandboxed("codex", "agent")).toBe(true);
    expect(startsSandboxed("muse", "full-access")).toBe(false);
    // Approving everything inside Muse Code's sandbox still has one.
    expect(startsSandboxed("muse", "allowAll")).toBe(true);
  });
});
