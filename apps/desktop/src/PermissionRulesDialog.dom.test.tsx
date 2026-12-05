// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { PermissionRuleFile } from "./generated/PermissionRuleFile";
import type { PermissionRules } from "./generated/PermissionRules";
import type { SessionDirectories } from "./generated/SessionDirectories";
import { LocaleProvider } from "./locale";
import { PermissionRulesDialog, type PermissionRulesTab } from "./PermissionRulesDialog";
import { callAgentd, pickWorkspacePath } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), pickWorkspacePath: vi.fn() }));
afterEach(cleanup);

const file = (scope: PermissionRuleFile["scope"], rest: Partial<PermissionRuleFile> = {}): PermissionRuleFile => ({
  scope, path: `/w/${scope}.json` as never, exists: true, allow: [], ask: [], deny: [], droppedRules: [], additionalDirectories: [], ...rest,
});
const rules = (files: PermissionRuleFile[]): PermissionRules => ({ agent: "claude", workspacePath: "/w" as never, files });
let current: PermissionRules;
let own: SessionDirectories;

beforeEach(() => {
  vi.resetAllMocks();
  current = rules([
    file("local", { deny: ["Bash(rm -rf:*)"], ignoredByGit: false }),
    file("project", { allow: ["Bash(npm test)"], ask: ["Bash(git push:*)"], additionalDirectories: ["../shared"] }),
    file("user", { exists: false }),
  ]);
  own = { sessionId: "s1" as never, directories: ["/x/notes" as never], running: false };
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    const params = raw as { scope: PermissionRuleFile["scope"]; behavior: "allow" | "ask" | "deny"; rule: string; directory: string; remove: boolean };
    if (method === "agent.permissions.change") {
      current = rules(current.files.map((entry) => entry.scope !== params.scope ? entry : {
        ...entry, [params.behavior]: params.remove ? entry[params.behavior].filter((item) => item !== params.rule) : [...entry[params.behavior], params.rule],
      }));
    }
    if (method === "agent.permissions.directory") {
      current = rules(current.files.map((entry) => entry.scope !== params.scope ? entry : {
        ...entry, additionalDirectories: params.remove ? entry.additionalDirectories.filter((item) => item !== params.directory) : [...entry.additionalDirectories, params.directory],
      }));
    }
    if (method === "session.directories.change") {
      own = { ...own, running: true, directories: params.remove ? own.directories.filter((item) => item !== params.directory) : [...own.directories, params.directory as never] };
    }
    return method.startsWith("session.directories") ? own : current;
  });
});

const open = (locale: "en" | "zh-Hans" = "en", options: { tab?: PermissionRulesTab; folder?: string; session?: boolean } = {}) => render(<LocaleProvider locale={locale}>
  <PermissionRulesDialog agentName="Claude Code" initialFolder={options.folder} initialTab={options.tab} onClose={vi.fn()} sessionId={options.session === false ? undefined : "s1"} workspacePath="/w" />
</LocaleProvider>);

it("shows each settings file's rules, deny first, where they are kept", async () => {
  open();
  const local = within(await screen.findByRole("region", { name: "This workspace, only you" }));
  expect(callAgentd).toHaveBeenCalledWith("agent.permissions.read", { agent: "claude", workspacePath: "/w" });
  expect(local.getByText("Bash(rm -rf:*)")).toBeTruthy();
  expect(local.getByText("Git does not ignore this file, so it could be committed.")).toBeTruthy();
  const project = within(screen.getByRole("region", { name: "This workspace, everyone" }));
  expect(project.getAllByRole("listitem").map((item) => item.textContent?.replace("×", ""))).toEqual(["Bash(git push:*)", "Bash(npm test)"]);
  // The folders are on their own tab.
  expect(project.queryByText("../shared")).toBeNull();
  expect(within(screen.getByRole("region", { name: "All your workspaces" })).getByText("No rules.")).toBeTruthy();
});

it("adds a rule where the person chose, and removes one", async () => {
  open();
  await screen.findByText("Bash(rm -rf:*)");
  fireEvent.click(screen.getByRole("button", { name: "Add rule" }));
  expect(screen.getByRole("alert").textContent).toBe("Write a rule first.");
  expect(callAgentd).not.toHaveBeenCalledWith("agent.permissions.change", expect.anything());
  fireEvent.change(screen.getByRole("textbox", { name: "Rule" }), { target: { value: " WebFetch(domain:docs.rs) " } });
  fireEvent.change(screen.getByRole("combobox", { name: "Behavior" }), { target: { value: "ask" } });
  fireEvent.change(screen.getByRole("combobox", { name: "Kept in" }), { target: { value: "user" } });
  fireEvent.click(screen.getByRole("button", { name: "Add rule" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", {
    agent: "claude", workspacePath: "/w", scope: "user", behavior: "ask", rule: "WebFetch(domain:docs.rs)", remove: false,
  }));
  expect(await within(screen.getByRole("region", { name: "All your workspaces" })).findByText("WebFetch(domain:docs.rs)")).toBeTruthy();
  expect((screen.getByRole("textbox", { name: "Rule" }) as HTMLInputElement).value).toBe("");
  fireEvent.click(screen.getByRole("button", { name: "Remove Bash(rm -rf:*)" }));
  await waitFor(() => expect(screen.queryByText("Bash(rm -rf:*)")).toBeNull());
  expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", expect.objectContaining({ scope: "local", behavior: "deny", rule: "Bash(rm -rf:*)", remove: true }));
});

// Muse Code's round for Claude Code's rules (round 11's F1 and F9).
it("marks a rule Claude Code drops, and lists the repository root's local settings as a file of their own", async () => {
  current = rules([
    file("local", { allow: ["bash(touch:*)", "Bash(npm test)"], droppedRules: ["bash(touch:*)"], ignoredByGit: true }),
    { ...file("repository_local", { deny: ["Read(./.env)"], ignoredByGit: false }), path: "/repo/.claude/settings.local.json" as never },
    file("project"),
    file("user", { exists: false }),
  ]);
  open();
  const local = within(await screen.findByRole("region", { name: "This workspace, only you" }));
  expect(local.getByText("bash(touch:*)").closest("li")!.textContent).toContain("Not read by Claude Code");
  expect(local.getByText("Bash(npm test)").closest("li")!.textContent).not.toContain("Not read by Claude Code");
  expect(local.getByText("Claude Code drops these when it reads the file, so they do not hold.")).toBeTruthy();
  const root = within(screen.getByRole("region", { name: "Repository root, only you" }));
  expect(root.getByText("/repo/.claude/settings.local.json")).toBeTruthy();
  expect(root.getByText("Git does not ignore this file, so it could be committed.")).toBeTruthy();
  // Each is removed from the file it is in.
  fireEvent.click(local.getByRole("button", { name: "Remove bash(touch:*)" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", expect.objectContaining({ scope: "local", behavior: "allow", rule: "bash(touch:*)", remove: true })));
  fireEvent.click(root.getByRole("button", { name: "Remove Read(./.env)" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", expect.objectContaining({ scope: "repository_local", behavior: "deny", rule: "Read(./.env)", remove: true })));
  // A new rule still goes to one of the three files Claude Code writes them to.
  expect([...(screen.getByRole("combobox", { name: "Kept in" }) as HTMLSelectElement).options].map((option) => option.value)).toEqual(["local", "project", "user"]);
});

it("says why a rule was refused in the reader's language, and a file it will not change", async () => {
  current = rules([file("local"), file("project", { unreadable: "It is not valid JSON." }), file("user")]);
  const reading = vi.mocked(callAgentd).getMockImplementation()!;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    if (method === "agent.permissions.change") throw new Error("remote RPC error -32602: Write a rule as Claude Code does: a tool's name, with what it matches in parentheses, such as Bash(npm run test:*).");
    return reading(method, raw);
  });
  open("zh-Hans");
  expect(await screen.findByText("保持原样：It is not valid JSON.")).toBeTruthy();
  fireEvent.change(screen.getByRole("textbox", { name: "规则" }), { target: { value: "not a rule" } });
  fireEvent.click(screen.getByRole("button", { name: "添加规则" }));
  expect((await screen.findByRole("alert")).textContent).toBe("请按 Claude Code 的写法填写规则：工具名，括号里写它匹配的内容，例如 Bash(npm run test:*)。");
});

it("lists the folders Claude Code reaches: the workspace, this conversation's and those the settings name", async () => {
  open("en", { tab: "folders" });
  expect(screen.getByRole("tab", { name: "Folders" }).getAttribute("aria-selected")).toBe("true");
  expect(within(screen.getByRole("region", { name: "The workspace" })).getByText("/w")).toBeTruthy();
  const conversation = within(await screen.findByRole("region", { name: "This conversation" }));
  expect(callAgentd).toHaveBeenCalledWith("session.directories.read", { sessionId: "s1" });
  expect(conversation.getByText("/x/notes")).toBeTruthy();
  expect(conversation.getByText("Claude Code is given these when this conversation's Agent starts.")).toBeTruthy();
  expect(within(await screen.findByRole("region", { name: "This workspace, everyone" })).getByText("../shared")).toBeTruthy();
  // A settings file naming no folder is left out here.
  expect(screen.queryByRole("region", { name: "All your workspaces" })).toBeNull();
  // From the rules, the tab is one click or arrow away.
  fireEvent.keyDown(screen.getByRole("tab", { name: "Folders" }), { key: "ArrowLeft" });
  expect(screen.getByRole("tab", { name: "Rules" }).getAttribute("aria-selected")).toBe("true");
});

it("adds a folder for this conversation unless told to keep it in a settings file, and removes one", async () => {
  open("en", { tab: "folders", folder: "../lib" });
  const path = await screen.findByRole<HTMLInputElement>("textbox", { name: "Folder" });
  expect(path.value).toBe("../lib");
  await screen.findByText("/x/notes");
  fireEvent.click(screen.getByRole("button", { name: "Add folder" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.directories.change", { sessionId: "s1", directory: "../lib", remove: false }));
  expect(await within(screen.getByRole("region", { name: "This conversation" })).findByText("../lib")).toBeTruthy();
  // Running now: nothing waits for a start.
  expect(screen.queryByText("Claude Code is given these when this conversation's Agent starts.")).toBeNull();
  expect(path.value).toBe("");
  fireEvent.change(path, { target: { value: "/srv/docs" } });
  fireEvent.change(screen.getByRole("combobox", { name: "For" }), { target: { value: "user" } });
  fireEvent.click(screen.getByRole("button", { name: "Add folder" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.directory", {
    agent: "claude", workspacePath: "/w", scope: "user", directory: "/srv/docs", remove: false,
  }));
  expect(await within(screen.getByRole("region", { name: "All your workspaces" })).findByText("/srv/docs")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Remove ../shared" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.directory", expect.objectContaining({ scope: "project", directory: "../shared", remove: true })));
  fireEvent.click(screen.getByRole("button", { name: "Remove /x/notes" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.directories.change", { sessionId: "s1", directory: "/x/notes", remove: true }));
  await waitFor(() => expect(screen.queryByText("/x/notes")).toBeNull());
});

it("takes a folder from the picker, and says a refusal in the reader's language", async () => {
  vi.mocked(pickWorkspacePath).mockResolvedValue("/home/me/lib");
  const reading = vi.mocked(callAgentd).getMockImplementation()!;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    if (method === "session.directories.change") throw new Error("remote RPC error -32602: There is no folder at that path.");
    return reading(method, raw);
  });
  open("zh-Hans", { tab: "folders" });
  await screen.findByText("/x/notes");
  fireEvent.click(screen.getByRole("button", { name: "添加文件夹" }));
  expect((await screen.findByRole("alert")).textContent).toBe("先填写文件夹路径。");
  fireEvent.click(screen.getByRole("button", { name: "选择…" }));
  await waitFor(() => expect(screen.getByRole<HTMLInputElement>("textbox", { name: "文件夹" }).value).toBe("/home/me/lib"));
  fireEvent.click(screen.getByRole("button", { name: "添加文件夹" }));
  expect((await screen.findByRole("alert")).textContent).toBe("这个路径上没有文件夹。");
});

it("opens a Codex conversation's own folders alone: no rules, no settings files", async () => {
  render(<LocaleProvider locale="en">
    <PermissionRulesDialog agent="codex" agentName="Codex" initialFolder="../lib" initialTab="folders" onClose={vi.fn()} sessionId="s1" workspacePath="/w" />
  </LocaleProvider>);
  expect(screen.getByRole("heading", { name: "Folders · Codex" })).toBeTruthy();
  expect(screen.queryByRole("tablist")).toBeNull();
  expect(screen.getByText("Folders besides the workspace that Codex can read, and edit when edits are allowed.")).toBeTruthy();
  const conversation = within(await screen.findByRole("region", { name: "This conversation" }));
  expect(conversation.getByText("/x/notes")).toBeTruthy();
  expect(conversation.getByText("Codex is given these when this conversation's Agent starts.")).toBeTruthy();
  // Its own folders are the only place to keep one.
  expect(screen.queryByRole("combobox", { name: "For" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Add folder" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.directories.change", { sessionId: "s1", directory: "../lib", remove: false }));
  // Running now: a turn under way keeps what it started with.
  expect(await screen.findByText("A turn under way keeps the folders it started with; the next one has these.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Remove /x/notes" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.directories.change", { sessionId: "s1", directory: "/x/notes", remove: true }));
  expect(callAgentd).not.toHaveBeenCalledWith("agent.permissions.read", expect.anything());
  expect(screen.queryByRole("region", { name: "This workspace, everyone" })).toBeNull();
});

it("offers only the settings files when opened without a conversation", async () => {
  open("en", { tab: "folders", session: false });
  await screen.findByText("../shared");
  expect(screen.queryByRole("region", { name: "This conversation" })).toBeNull();
  expect(screen.getAllByRole("option").map((option) => option.textContent)).toEqual(["This workspace, only you", "This workspace, everyone", "All your workspaces"]);
  expect(callAgentd).not.toHaveBeenCalledWith("session.directories.read", expect.anything());
});

// Codex's, Antigravity's and Grok Build's own rules, as agent.permissions.read shapes them.
const openFor = (agent: "codex" | "antigravity" | "grok", agentName: string, locale: "en" | "zh-Hans" = "en") => render(<LocaleProvider locale={locale}>
  <PermissionRulesDialog agent={agent} agentName={agentName} onClose={vi.fn()} sessionId="s1" workspacePath="/w" />
</LocaleProvider>);

it("says once that Codex applies none of its rules while a file fails to load, with Codex's words for that file", async () => {
  const off = "Codex applies no rule of any rules file right now: /home/u/.codex/rules/broken.rules fails to load, and Codex then drops them all.";
  current = { agent: "codex", workspacePath: "/w" as never, files: [
    file("user", { path: "/home/u/.codex/rules/default.rules" as never,
      codex: { revision: "r1", rules: [{ line: 1, rule: "prefix_rule(pattern=[\"rm\"], decision=\"forbidden\")", behavior: "deny" }], notAppliedReason: off } }),
    file("user", { path: "/home/u/.codex/rules/broken.rules" as never,
      codex: { revision: "r2", rules: [], loadError: "failed to parse policy at /home/u/.codex/rules/broken.rules\n\nCaused by:\n    unexpected token", notAppliedReason: off } }),
  ] };
  vi.mocked(callAgentd).mockImplementation(async () => current);
  openFor("codex", "Codex", "zh-Hans");
  expect((await screen.findAllByRole("alert")).map((alert) => alert.textContent)).toEqual([
    "Codex 当前不会应用任何规则文件中的规则：/home/u/.codex/rules/broken.rules 加载失败，因此 Codex 忽略了全部规则文件。",
  ]);
  const kept = within(screen.getByRole("region", { name: "你的所有工作区 · default.rules" }));
  expect(kept.getByRole("listitem").textContent).toContain("第 1 行 · 当前未生效");
  const broken = within(screen.getByRole("region", { name: "你的所有工作区 · broken.rules" }));
  expect(broken.getByRole("note").textContent).toContain("Codex 无法加载此文件");
  expect(broken.getByRole("note").querySelector("pre")?.textContent).toContain("Caused by:\n    unexpected token");
});

it("lists Codex's .rules files in their own order, says rules wait for the project's trust, and checks a command now and once trusted", async () => {
  const pending = "These rules take effect when you open a Codex conversation here and choose to trust the project.";
  current = { agent: "codex", workspacePath: "/w" as never, files: [
    file("user", { path: "/home/u/.codex/rules/default.rules" as never, deny: ["prefix_rule(pattern=[\"rm\", \"-rf\"], decision=\"forbidden\")"],
      codex: { revision: "r1", rules: [
        { line: 1, rule: "prefix_rule(pattern=[\"rm\", \"-rf\"], decision=\"forbidden\")", behavior: "deny" },
        { line: 4, rule: "prefix_rule(pattern=[\"make\"], decision=mode)" },
      ] } }),
    file("project", { path: "/w/.codex/rules/default.rules" as never, codex: { revision: "r2", rules: [{ line: 2, rule: "prefix_rule(pattern=[\"git\", \"push\"], decision=\"forbidden\")", behavior: "deny" }], pendingTrustReason: pending } }),
  ] };
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "agent.permissions.check") return { files: ["/home/u/.codex/rules/default.rules"], matchedRules: [],
      ifTrusted: { files: ["/home/u/.codex/rules/default.rules", "/w/.codex/rules/default.rules"], behavior: "deny", matchedRules: [{ matchedPrefix: ["git", "push"], behavior: "deny", resolvedProgram: "/usr/bin/git" }] } };
    return current;
  });
  openFor("codex", "Codex", "zh-Hans");
  expect(screen.getByRole("heading", { name: "命令规则 · Codex" })).toBeTruthy();
  const user = within(await screen.findByRole("region", { name: "你的所有工作区 · default.rules" }));
  expect(callAgentd).toHaveBeenCalledWith("agent.permissions.read", { agent: "codex", workspacePath: "/w" });
  expect(callAgentd).not.toHaveBeenCalledWith("session.directories.read", expect.anything());
  expect(user.getAllByRole("listitem").map((item) => item.textContent?.replace("×", ""))).toEqual([
    "拒绝prefix_rule(pattern=[\"rm\", \"-rf\"], decision=\"forbidden\")第 1 行",
    "由代码决定prefix_rule(pattern=[\"make\"], decision=mode)第 4 行",
  ]);
  const project = within(screen.getByRole("region", { name: "此工作区，所有人 · default.rules" }));
  expect(project.getByRole("note").textContent).toBe("在这里打开 Codex 对话并选择信任这个项目之后，这些规则才生效。");

  // A rule made from the words a command starts with, Codex's decision beside it, in the file chosen.
  fireEvent.change(screen.getByRole("textbox", { name: "规则" }), { target: { value: "git push --force" } });
  fireEvent.change(screen.getByRole("combobox", { name: "处理方式" }), { target: { value: "deny" } });
  fireEvent.change(screen.getByRole("combobox", { name: "规则文件" }), { target: { value: "/w/.codex/rules/default.rules" } });
  fireEvent.click(screen.getByRole("button", { name: "添加规则" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", {
    agent: "codex", workspacePath: "/w", scope: "project", behavior: "deny", remove: false,
    rule: "prefix_rule(pattern=[\"git\", \"push\", \"--force\"], decision=\"forbidden\")", codex: { filePath: "/w/.codex/rules/default.rules", revision: "r2" },
  }));
  fireEvent.click(user.getByRole("button", { name: "删除 prefix_rule(pattern=[\"make\"], decision=mode)" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", expect.objectContaining({
    scope: "user", remove: true, codex: { filePath: "/home/u/.codex/rules/default.rules", revision: "r1", line: 4 },
  })));

  // Checked now, and as it would be once the project is trusted.
  fireEvent.change(screen.getByRole("textbox", { name: "命令" }), { target: { value: "git push origin \"main branch\"" } });
  fireEvent.click(screen.getByRole("button", { name: "预演" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.check", { agent: "codex", workspacePath: "/w", command: ["git", "push", "origin", "main branch"] }));
  const result = await screen.findByRole("status");
  expect(result.textContent).toContain("现在：没有规则匹配，由审批模式决定");
  expect(result.textContent).toContain("信任这个项目之后：拒绝");
  expect(result.textContent).toContain("git push");
  expect(result.textContent).toContain("运行的是 /usr/bin/git");
});

it("shows Antigravity's one global list, says why its other layers hold none, and adds a rule there", async () => {
  current = { agent: "antigravity", workspacePath: "/w" as never, files: [
    file("local", { path: "/w/.agents" as never, exists: false, applied: false,
      unreadable: "Unavailable for Antigravity in Synchord: each conversation runs in its own isolated private project, and Antigravity's language server ignores project-level permissionGrants for non-sidecar projects. Edit global rules under User settings instead." }),
    file("project", { path: "/w/.agents/settings.json" as never, exists: false, applied: false,
      unreadable: "Unavailable for Antigravity: the language server reads no repository-shared permission rules file, and agy's ~/.gemini/antigravity-cli/settings.json is CLI-only and never read by the language server. Edit global rules under User settings instead." }),
    file("user", { path: "/home/u/.gemini/config/config.json" as never, applied: true, deny: ["command(rm -rf)"] }),
  ] };
  openFor("antigravity", "Antigravity", "zh-Hans");
  const local = within(await screen.findByRole("region", { name: "此工作区，仅自己" }));
  expect(local.getByText(/^在 Synchord 中，Antigravity 无法使用这一层/)).toBeTruthy();
  expect(local.queryByText("不共享：不会进入仓库。")).toBeNull();
  expect(local.queryByRole("button")).toBeNull();
  const user = within(screen.getByRole("region", { name: "你的所有工作区" }));
  expect(user.getByText("Antigravity 自己的设置：所有对话、所有文件夹都用。")).toBeTruthy();
  expect(user.getByText("command(rm -rf)")).toBeTruthy();
  // Its global list is the one place a rule can go.
  expect([...(screen.getByRole("combobox", { name: "保存到" }) as HTMLSelectElement).options].map((option) => option.value)).toEqual(["user"]);
  fireEvent.change(screen.getByRole("textbox", { name: "规则" }), { target: { value: "command(git diff)" } });
  fireEvent.click(screen.getByRole("button", { name: "添加规则" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", { agent: "antigravity", workspacePath: "/w", scope: "user", behavior: "allow", rule: "command(git diff)", remove: false }));
});

it("shows Grok Build's rules with when they apply, a folder file not yet trusted, and its structured rules, and removes one", async () => {
  current = { agent: "grok", workspacePath: "/w" as never,
    note: "Grok Build 1.0.89 reads [permission] rules when a conversation starts or reloads (session/new or session/load), without needing to restart the grok agent process; an already-open conversation keeps its previous rules until reopened. User ~/.grok/config.toml applies everywhere; project .grok/config.toml applies once Grok Build trusts the folder (trusted_folders.toml). Evaluation is deny > ask > allow across all active files.",
    files: [
      file("local", { path: "/w/.grok/config.local.toml" as never, exists: false, applied: false,
        unreadable: "Grok Build has no native .grok/config.local.toml. Edit project rules in .grok/config.toml or global rules in ~/.grok/config.toml (personal uncommitted project rules use .claude/settings.local.json when Claude compatibility is enabled)." }),
      file("project", { path: "/w/.grok/config.toml" as never, applied: false, ask: ["Bash(git push *)"], rules: [{ action: "deny", tool: "bash", pattern: "rm -rf *" }] }),
      file("user", { path: "/home/u/.grok/config.toml" as never, applied: true, allow: ["Read(src/**)"], rules: [] }),
    ] };
  openFor("grok", "Grok Build");
  expect(screen.getByRole("heading", { name: "Permission rules · Grok Build" })).toBeTruthy();
  const project = within(await screen.findByRole("region", { name: "This workspace, everyone" }));
  expect(screen.getByText(/^Grok Build 1\.0\.89 reads \[permission\] rules when a conversation starts/)).toBeTruthy();
  expect(project.getByRole("note").textContent).toBe("Not in effect yet: Grok Build applies this folder's rules once it trusts the folder.");
  expect(project.getByText("{ tool = \"bash\", pattern = \"rm -rf *\" }")).toBeTruthy();
  expect(project.getByText("Bash(git push *)")).toBeTruthy();
  expect(screen.getByText(/^Grok Build has no native \.grok\/config\.local\.toml/)).toBeTruthy();
  // A folder of Grok Build's own has no folders tab.
  expect(screen.queryByRole("tablist")).toBeNull();
  expect([...(screen.getByRole("combobox", { name: "Kept in" }) as HTMLSelectElement).options].map((option) => option.value)).toEqual(["project", "user"]);
  fireEvent.click(project.getByRole("button", { name: "Remove { tool = \"bash\", pattern = \"rm -rf *\" }" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.permissions.change", {
    agent: "grok", workspacePath: "/w", scope: "project", behavior: "deny", rule: "", remove: true, structuredRule: { action: "deny", tool: "bash", pattern: "rm -rf *" },
  }));
});
