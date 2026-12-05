// @vitest-environment jsdom
import { StrictMode } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ToolsExtensionsDialog } from "./ToolsExtensionsDialog";
import type { AgentExtensions } from "./generated/AgentExtensions";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { ApplyExtensionActionResponse } from "./generated/ApplyExtensionActionResponse";
import type { PluginCatalog } from "./generated/PluginCatalog";
import type { SessionCommand } from "./generated/SessionCommand";
import { callAgentd, listenAgentdNotifications } from "./rpc";
// agentdText.test.ts holds it to agentd's source.
import { STILL_REFRESHING } from "./agentdText";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), listenAgentdNotifications: vi.fn() }));
/** What agentd sends while the page is open. */
let notify: (event: { method: string; params: unknown }) => void = () => undefined;
afterEach(cleanup);
const agents: AgentDescriptor[] = [
  { id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] },
  { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] },
  { id: "muse", name: "Muse Code", available: false, capabilities: [], models: [], reasoningEfforts: [] },
];
const props = { agents, workspacePath: "/project", connected: true, onClose: vi.fn() };
function data(agent: "claude" | "codex", workspacePath = "/project", sessionId?: string): AgentExtensions {
  return {
    agent, workspacePath: workspacePath as never, sessionId: sessionId as never, browserBridge: true,
    sections: [
      { kind: "plugins", status: "ready", source: "CLI plugin list", entries: [{ name: `${agent}-plugin`, status: "disabled", description: "A reported plugin" }], truncated: false, issueCount: 0 },
      { kind: "mcp_servers", status: "ready", source: "CLI MCP list", entries: [], truncated: false, issueCount: 0 },
      { kind: "commands", status: "unavailable", source: "", entries: [], detail: "No command listing interface", truncated: false, issueCount: 0 },
    ],
  };
}
beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(listenAgentdNotifications).mockImplementation(async (handler) => {
    notify = handler as typeof notify;
    return () => undefined;
  });
  vi.mocked(callAgentd).mockImplementation(async (_method, raw) => {
    const params = raw as { agent: "claude" | "codex"; workspacePath: string; sessionId?: string };
    return data(params.agent, params.workspacePath, params.sessionId);
  });
});
/** Shows an Agent's tab and answers what is in it. */
function card(name: string) {
  const tab = screen.getByRole("tab", { name: new RegExp(`^${name}`) });
  fireEvent.click(tab);
  return within(document.getElementById(tab.getAttribute("aria-controls")!) as HTMLElement);
}
/** Shows one kind of the shown Agent's extensions and answers its page. */
function page(name: string, scope: Pick<typeof screen, "getByRole"> = screen) {
  fireEvent.click(scope.getByRole("button", { name: new RegExp(`^${name}( |$)`) }));
  return within(scope.getByRole("region", { name }));
}
/** Opens a row's menu, where its less common actions are, and answers one. */
function more(name: string, action: string) {
  fireEvent.click(screen.getByRole("button", { name: `More for ${name}` }));
  return screen.getByRole("menuitem", { name: `${action} ${name}` });
}
/** A row's switch: on while the Agent has it enabled. */
const enabled = (name: string) => screen.getByRole("switch", { name: `Enable ${name}` }) as HTMLInputElement;
/** Shows, or hides again, what is behind the shown page. */
function about(scope: Pick<typeof screen, "getByRole"> = screen) {
  fireEvent.click(scope.getByRole("button", { name: "About this page" }));
}

it("reads installed Agents once on opening even with replayed effects, and again on Refresh", async () => {
  const view = render(<StrictMode><ToolsExtensionsDialog {...props} /></StrictMode>);
  await screen.findByText("claude-plugin");
  expect(callAgentd).toHaveBeenCalledTimes(2);
  expect(callAgentd).toHaveBeenCalledWith("agent.extensions", { agent: "claude", workspacePath: "/project", sessionId: undefined });
  expect(screen.getByRole("tab", { name: "Muse Code Not installed" })).toBeTruthy();
  expect(card("Muse Code").getByText("Synchord did not find this Agent on this machine.")).toBeTruthy();
  view.rerender(<StrictMode><ToolsExtensionsDialog {...props} agents={[...agents]} /></StrictMode>);
  expect(callAgentd).toHaveBeenCalledTimes(2);
  fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledTimes(4));
});

it("keeps unavailable distinct from a reported empty list and separates the Synchord addition", async () => {
  render(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("claude-plugin");
  const claude = card("Claude Code");
  // The first kind is shown; a row with no switch says its state in words.
  expect(claude.getByText("Disabled")).toBeTruthy();
  expect(claude.queryByText("codex-plugin")).toBeNull();
  // One kind at a time, each counted beside its name.
  expect(claude.getByRole("button", { name: "Plugins 1" }).getAttribute("aria-current")).toBe("true");
  expect(page("MCP servers", claude).getByText("The Agent reported an empty list.")).toBeTruthy();
  expect(claude.getByRole("button", { name: "MCP servers 0" }).getAttribute("aria-current")).toBe("true");
  expect(claude.queryByText("claude-plugin")).toBeNull();
  expect(claude.getByRole("button", { name: "Slash commands Not reported" })).toBeTruthy();
  expect(page("Slash commands", claude).getByText("No command listing interface")).toBeTruthy();
  expect(claude.getByText("Synchord browser bridge")).toBeTruthy();
  // Not a Windows desktop here: no Windows tool.
  expect(claude.queryByText("Synchord Windows tool")).toBeNull();
});

it("shows the Windows tool beside the browser when the desktop offers it", async () => {
  vi.mocked(callAgentd).mockImplementation(async (_method, raw) => {
    const params = raw as { agent: "claude" | "codex"; workspacePath: string; sessionId?: string };
    return { ...data(params.agent, params.workspacePath, params.sessionId), windowsBridge: true };
  });
  render(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("claude-plugin");
  const claude = card("Claude Code");
  expect(claude.getByText("Synchord Windows tool")).toBeTruthy();
  // What it does is said when asked for.
  expect(claude.queryByText(/asking for your approval first except in a conversation in full access/)).toBeNull();
  about(claude);
  expect(claude.getByText(/asking for your approval first except in a conversation in full access/)).toBeTruthy();
});

// Codex's plugin list fetches its remote catalog when its copy is old: the
// first read, answered at agentd's limit, said "still refreshing" and the page
// called it a failure until Refresh was pressed.
it("names where each row comes from in the reader's words, whatever the Agent calls the place", async () => {
  const long = "Covers modeling, animation, lighting and renders. ".repeat(12).trim();
  vi.mocked(callAgentd).mockImplementation(async (_method, raw) => {
    const params = raw as { agent: "claude" | "codex"; workspacePath: string; sessionId?: string };
    const reported = data(params.agent, params.workspacePath, params.sessionId);
    if (params.agent !== "claude") return reported;
    // Claude Code's synced plugin and a plugin's server, Muse Code's
    // bundled skill, Codex's hook from a device policy.
    reported.sections[0].entries = [
      { name: "engineering@synced", scope: "synced" },
      { name: "plugin:engineering:slack", scope: "dynamic" },
      { name: "blender", scope: "bundled", description: long },
      { name: "PreToolUse", scope: "mdm" },
      // A repository's skill whose switch is kept in the user's settings.
      { name: "repo-skill", scope: "repo", status: "enabled", management: { reference: "codex:repo-skill", scope: "user", effect: "configuration", actions: ["disable"] } },
    ];
    return reported;
  });
  render(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("engineering@synced");
  const claude = card("Claude Code");
  // The page says what its kind is.
  expect(claude.getByText("Packages that bring skills, commands, MCP servers or hooks in one install.")).toBeTruthy();
  expect(claude.getByText("Synced from claude.ai")).toBeTruthy();
  expect(claude.getByText("Plugin or command line")).toBeTruthy();
  expect(claude.getByText("Built in")).toBeTruthy();
  expect(claude.getByText("Managed policy")).toBeTruthy();
  expect(claude.getByText("Repository")).toBeTruthy();
  expect(claude.queryByText("User settings")).toBeNull();
  // Cut to two lines on the page, whole on hover.
  expect(claude.getByTitle(long).textContent).toBe(long);
});

// Claude Code names a failed server's cause the person can fix (its
// `error_code`); the row says that cause and what fixes it, and nothing for a
// failure it gives no cause for (the error text never reaches the page).
it("says why a server failed where its Agent names a cause the person can fix", async () => {
  vi.mocked(callAgentd).mockImplementation(async (_method, raw) => {
    const params = raw as { agent: "claude" | "codex"; workspacePath: string; sessionId?: string };
    const reported = data(params.agent, params.workspacePath, params.sessionId);
    if (params.agent !== "claude") return reported;
    reported.sections[1].entries = [
      { name: "connector", status: "failed", scope: "claudeai", failure: "claude_ai_sign_in_rejected" },
      { name: "project-server", status: "failed", scope: "project", failure: "approval_required" },
      { name: "other-failure", status: "failed", scope: "user" },
    ];
    return reported;
  });
  render(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("claude-plugin");
  const servers = page("MCP servers", card("Claude Code"));
  expect(servers.getByText("claude.ai refused Claude Code's sign-in. Sign in again with Claude Code's own CLI (/login), then reconnect this server.")).toBeTruthy();
  expect(servers.getByText("From this project's own .mcp.json, waiting for your approval: run claude in a terminal in this project and approve it with /mcp.")).toBeTruthy();
  const other = servers.getByText("other-failure").closest(".extension-entry") as HTMLElement;
  expect(other.querySelector(".extension-failure")).toBeNull();
  expect(within(other).getByText("Failed")).toBeTruthy();
});

it("reads an Agent again while one of its lists is still refreshing, and does not call it failed", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const asked: string[] = [];
  vi.mocked(callAgentd).mockImplementation(async (_method, raw) => {
    const params = raw as { agent: "claude" | "codex"; workspacePath: string };
    asked.push(params.agent);
    const listed = data(params.agent, params.workspacePath);
    if (params.agent !== "codex" || asked.filter((agent) => agent === "codex").length > 1) return listed;
    return { ...listed, sections: listed.sections.map((section) => section.kind === "plugins"
      ? { ...section, status: "error" as const, entries: [], detail: STILL_REFRESHING } : section) };
  });
  render(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("claude-plugin");
  const codex = card("Codex");
  const plugins = await codex.findByRole("button", { name: /^Plugins Refreshing/ });
  expect(plugins.classList.contains("failed")).toBe(false);
  expect(page("Plugins", codex).getByText("The Agent is still refreshing this list; it shows here once it is read.")).toBeTruthy();
  await act(async () => { vi.advanceTimersByTime(5000); });
  expect(await codex.findByText("codex-plugin")).toBeTruthy();
  // Codex alone was read again; Claude Code's page was left as it was.
  expect(asked.filter((agent) => agent === "codex")).toHaveLength(2);
  expect(asked.filter((agent) => agent === "claude")).toHaveLength(1);
  vi.useRealTimers();
});

it("continues showing other Agents when one read fails", async () => {
  vi.mocked(callAgentd).mockImplementation(async (_method, raw) => {
    if ((raw as { agent: string }).agent === "claude") throw Error("backend failure");
    return data("codex");
  });
  render(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("codex-plugin");
  expect(screen.getByRole("tab", { name: "Claude Code Read failed" }).getAttribute("aria-selected")).toBe("true");
  expect(card("Claude Code").getByText("Could not read this Agent. Refresh to try again.")).toBeTruthy();
  expect(card("Codex").getByText("codex-plugin")).toBeTruthy();
});

it("uses only the selected live conversation and does not show results from a previous workspace", async () => {
  let finish!: (value: AgentExtensions) => void;
  vi.mocked(callAgentd).mockImplementation(async (_method, raw) => {
    const params = raw as { agent: "claude" | "codex"; workspacePath: string };
    if (params.workspacePath === "/old" && params.agent === "claude") return new Promise<AgentExtensions>((resolve) => { finish = resolve; });
    return data(params.agent, params.workspacePath);
  });
  const view = render(<ToolsExtensionsDialog {...props} workspacePath="/old" liveSession={{ agent: "claude", id: "live" }} />);
  expect(callAgentd).toHaveBeenCalledWith("agent.extensions", { agent: "claude", workspacePath: "/old", sessionId: "live" });
  expect(callAgentd).toHaveBeenCalledWith("agent.extensions", { agent: "codex", workspacePath: "/old", sessionId: undefined });
  view.rerender(<ToolsExtensionsDialog {...props} workspacePath="/new" />);
  await screen.findByText("claude-plugin");
  const old = data("claude", "/old");
  old.sections[0].entries[0].name = "old-workspace-plugin";
  await act(async () => finish(old));
  expect(screen.queryByText("old-workspace-plugin")).toBeNull();
  about();
  expect(screen.getByText("/new")).toBeTruthy();
});

it("does not query while disconnected and discards readings when the host disconnects", async () => {
  const view = render(<ToolsExtensionsDialog {...props} connected={false} />);
  expect(callAgentd).not.toHaveBeenCalled();
  expect((screen.getByRole("button", { name: "Refresh" }) as HTMLButtonElement).disabled).toBe(true);
  view.rerender(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("claude-plugin");
  view.rerender(<ToolsExtensionsDialog {...props} connected={false} />);
  expect(screen.queryByText("claude-plugin")).toBeNull();
  expect(callAgentd).toHaveBeenCalledTimes(2);
});

it("says in the pane that tools are read for a folder when there is none", () => {
  render(<ToolsExtensionsDialog {...props} workspacePath="" />);
  expect(callAgentd).not.toHaveBeenCalled();
  expect(within(screen.getByRole("tabpanel")).getByText("Tools are read for a folder: open a conversation or choose a project first.")).toBeTruthy();
});

it("closes through the shared Escape behavior", async () => {
  render(<ToolsExtensionsDialog {...props} />);
  await screen.findByText("claude-plugin");
  fireEvent.keyDown(document, { key: "Escape" });
  expect(props.onClose).toHaveBeenCalledOnce();
});

const commands: SessionCommand[] = [
  { name: "usage", description: "Read usage", aliases: [], action: { type: "show_usage" } },
  { name: "review", description: "Review with instructions", inputHint: "[instructions]", aliases: [], action: { type: "prompt" } },
  { name: "model", description: "Change model", inputHint: "<model>", aliases: [], action: { type: "set_config_option", config_id: "model" } },
  { name: "terminal", description: "Terminal action", aliases: [], action: { type: "unavailable", reason: "Only available in the terminal" } },
];
const modelOption = { id: "model", name: "Model", currentValue: "one", changeBehavior: "live" as const, choices: [{ value: "two", name: "Second model" }] };

it.each<AgentKind>(["codex", "claude", "grok", "muse", "antigravity"])("runs %s commands only in their owning conversation even when its inventory fails", async (agent) => {
  vi.mocked(callAgentd).mockRejectedValue(new Error("Inventory unavailable"));
  const onRunCommand = vi.fn();
  const liveSession = { agent, id: `${agent}-session`, commands };
  render(<ToolsExtensionsDialog {...props} agents={[{ ...agents[0], id: agent }]} liveSession={liveSession} onRunCommand={onRunCommand} />);
  // With nothing else read, the conversation's page is the one shown.
  await screen.findByText("Read failed");
  fireEvent.change(screen.getByRole("combobox", { name: "Command" }), { target: { value: "usage" } });
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  expect(onRunCommand).toHaveBeenCalledTimes(1);
  expect(onRunCommand).toHaveBeenCalledWith(`${agent}-session`, "/usage");
  expect(callAgentd).toHaveBeenCalledTimes(1);
  expect(callAgentd).toHaveBeenCalledWith("agent.extensions", { agent, workspacePath: "/project", sessionId: `${agent}-session` });
});

it("offers the conversation's page while the Agent's listing is still being read", async () => {
  let finish!: (value: AgentExtensions) => void;
  vi.mocked(callAgentd).mockImplementation(() => new Promise<AgentExtensions>((resolve) => { finish = resolve; }));
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} liveSession={{ agent: "claude", id: "live", commands }} onRunCommand={vi.fn()} />);
  // Nothing is shown unasked, so no page is taken away when the listing arrives.
  expect(screen.queryByRole("region")).toBeNull();
  expect(page("This conversation").getByRole("combobox", { name: "Command" })).toBeTruthy();
  await act(async () => finish(data("claude", "/project", "live")));
  // The kinds are listed, and the page that was asked for stays.
  expect(screen.getByRole("button", { name: "Plugins 1" })).toBeTruthy();
  expect(screen.getByRole("region", { name: "This conversation" })).toBeTruthy();
  expect(screen.queryByText("claude-plugin")).toBeNull();
});

it("collects prompt arguments and catalog-backed configuration values without mixing them", async () => {
  const onRunCommand = vi.fn();
  render(<ToolsExtensionsDialog {...props} liveSession={{ agent: "claude", id: "live", commands, configOptions: [modelOption] }} onRunCommand={onRunCommand} />);
  await screen.findByText("claude-plugin");
  const selector = page("This conversation").getByRole("combobox", { name: "Command" });
  fireEvent.change(selector, { target: { value: "review" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Arguments" }), { target: { value: " Check the parser " } });
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  expect(onRunCommand).toHaveBeenLastCalledWith("live", "/review Check the parser");
  fireEvent.change(selector, { target: { value: "model" } });
  expect((screen.getByRole("button", { name: "Run command" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(screen.getByRole("combobox", { name: "Model" }), { target: { value: "two" } });
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  expect(onRunCommand).toHaveBeenLastCalledWith("live", "/model two");
  fireEvent.change(selector, { target: { value: "usage" } });
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  expect(onRunCommand).toHaveBeenLastCalledWith("live", "/usage");
  // Another Agent has no page for this conversation.
  const codex = card("Codex");
  expect(codex.queryByRole("button", { name: "This conversation" })).toBeNull();
  expect(codex.queryByRole("button", { name: "Run command" })).toBeNull();
});

it("blocks unavailable, restart-only and busy commands and clears the selection for a different conversation", async () => {
  const onRunCommand = vi.fn();
  const liveSession = { agent: "claude" as const, id: "live", commands, configOptions: [{ ...modelOption, changeBehavior: "new_session" as const }] };
  const view = render(<ToolsExtensionsDialog {...props} liveSession={liveSession} onRunCommand={onRunCommand} />);
  await screen.findByText("claude-plugin");
  page("This conversation");
  fireEvent.change(screen.getByRole("combobox", { name: "Command" }), { target: { value: "terminal" } });
  expect(screen.getByRole("status").textContent).toContain("Only available in the terminal");
  expect((screen.getByRole("button", { name: "Run command" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(screen.getByRole("combobox", { name: "Command" }), { target: { value: "model" } });
  expect(screen.getByRole("status").textContent).toContain("requires a new conversation");
  expect((screen.getByRole("button", { name: "Run command" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(screen.getByRole("combobox", { name: "Command" }), { target: { value: "usage" } });
  view.rerender(<ToolsExtensionsDialog {...props} liveSession={liveSession} commandsBusy onRunCommand={onRunCommand} />);
  fireEvent.click(screen.getByRole("button", { name: "Run command" }));
  expect(onRunCommand).not.toHaveBeenCalled();
  view.rerender(<ToolsExtensionsDialog {...props} liveSession={{ ...liveSession, id: "different" }} onRunCommand={onRunCommand} />);
  // The page stays the one shown, now the other conversation's.
  expect((screen.getByRole("combobox", { name: "Command" }) as HTMLSelectElement).value).toBe("");
  view.rerender(<ToolsExtensionsDialog {...props} liveSession={liveSession} connected={false} onRunCommand={onRunCommand} />);
  expect(screen.queryByRole("button", { name: "Run command" })).toBeNull();
});

function managed(agent: AgentKind, status = "enabled", workspacePath = "/project", sessionId?: string): AgentExtensions {
  return { agent, workspacePath: workspacePath as never, sessionId: sessionId as never, browserBridge: false, sections: [{ kind: "plugins", status: "ready", source: "Native plugin listing", truncated: false, issueCount: 0, entries: [{ name: "sample", status, management: { reference: `${agent}:${workspacePath}:${sessionId ?? "config"}`, scope: "user", effect: "configuration", actions: status === "enabled" ? ["disable"] : ["enable"] } }] }] };
}

it.each<AgentKind>(["codex", "claude", "grok", "muse", "antigravity"])("applies %s management using the exact identity and shows the fresh state", async (agent) => {
  const original = managed(agent);
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.extensions" ? original : { status: "confirmed", scope: "user", effect: "configuration", inventory: managed(agent, "disabled") });
  render(<ToolsExtensionsDialog {...props} agents={[{ ...agents[0], id: agent }]} />);
  await screen.findByText("sample");
  expect(screen.getByText("User settings")).toBeTruthy();
  // What a change does is behind the list until one is made.
  expect(screen.queryByText(/^Updates configuration/)).toBeNull();
  about();
  expect(screen.getByText(/^Updates configuration/)).toBeTruthy();
  about();
  // Its switch says it is on, so no word does.
  expect(enabled("sample").checked).toBe(true);
  expect(screen.queryByText("Enabled")).toBeNull();
  fireEvent.click(enabled("sample"));
  await waitFor(() => expect(enabled("sample").checked).toBe(false));
  expect(screen.getByText(/Change confirmed by the Agent/)).toBeTruthy();
  expect(screen.getByText(/^Updates configuration/)).toBeTruthy();
  expect(callAgentd).toHaveBeenCalledWith("agent.extension.apply", { agent, workspacePath: "/project", sessionId: undefined, kind: "plugins", reference: original.sections[0].entries[0].management!.reference, action: "disable" });
  expect(callAgentd).toHaveBeenCalledTimes(2);
});

it("waits for acknowledgement without an optimistic toggle or duplicate operation", async () => {
  let resolve!: (value: unknown) => void;
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.extensions" ? managed("claude") : new Promise((done) => { resolve = done; }));
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  await screen.findByText("sample");
  fireEvent.click(enabled("sample")); fireEvent.click(enabled("sample"));
  expect(enabled("sample").disabled).toBe(true);
  expect(enabled("sample").checked).toBe(true);
  expect(screen.getByRole("status").textContent).toBe("Applying…");
  expect(callAgentd).toHaveBeenCalledTimes(2);
  await act(async () => resolve({ status: "accepted", scope: "user", effect: "configuration", inventory: managed("claude") }));
  expect(screen.getByText(/does not report the resulting state/)).toBeTruthy();
  expect(screen.queryByText(/Change confirmed/)).toBeNull();
});

it("reads state after a failed acknowledgement without repeating the mutation", async () => {
  let reads = 0;
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "agent.extension.apply") throw new Error("Operation not confirmed");
    return managed("claude", reads++ === 0 ? "enabled" : "disabled");
  });
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  await screen.findByText("sample");
  fireEvent.click(enabled("sample"));
  await waitFor(() => expect(enabled("sample").checked).toBe(false));
  expect(screen.getByRole("alert").textContent).toContain("Operation not confirmed");
  expect(vi.mocked(callAgentd).mock.calls.filter(([method]) => method === "agent.extension.apply")).toHaveLength(1);
  expect(reads).toBe(2);
});

it("ignores a late operation result after changing the workspace", async () => {
  let resolve!: (value: unknown) => void;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    if (method === "agent.extension.apply") return new Promise((done) => { resolve = done; });
    return managed("claude", "enabled", (raw as { workspacePath: string }).workspacePath);
  });
  const view = render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  await screen.findByText("sample");
  fireEvent.click(enabled("sample"));
  view.rerender(<ToolsExtensionsDialog {...props} agents={[agents[0]]} workspacePath="/other" />);
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.extensions", { agent: "claude", workspacePath: "/other", sessionId: undefined }));
  await screen.findByText("sample");
  await act(async () => resolve({ status: "confirmed", scope: "user", effect: "configuration", inventory: managed("claude", "disabled") }));
  expect(screen.queryByText(/Change confirmed/)).toBeNull();
  expect(enabled("sample").checked).toBe(true);
});

it("keeps the live conversation identity and refreshes its skills after management", async () => {
  const refresh = vi.fn();
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.extensions" ? managed("claude", "enabled", "/project", "live") : { status: "unconfirmed", scope: "user", effect: "configuration", inventory: managed("claude", "enabled", "/project", "live") });
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} liveSession={{ agent: "claude", id: "live" }} skills={{ data: undefined, loading: false, error: undefined, refresh }} />);
  await screen.findByText("sample");
  fireEvent.click(enabled("sample"));
  await screen.findByText(/requested state is not confirmed/);
  expect(callAgentd).toHaveBeenCalledWith("agent.extension.apply", expect.objectContaining({ sessionId: "live", reference: "claude:/project:live" }));
  expect(refresh).toHaveBeenCalledOnce();
  expect(enabled("sample").checked).toBe(true);
});

function mcpInventory(agent: AgentKind, names: string[], extra: Partial<AgentExtensions> = {}, status: "ready" | "error" = "ready"): AgentExtensions {
  return {
    agent, workspacePath: "/project" as never, browserBridge: false,
    mcpAdd: agent === "claude" ? { scopes: ["local", "user", "project"], headers: true } : { scopes: ["user"], headers: false },
    sections: [{ kind: "mcp_servers", status, source: "CLI MCP list", truncated: false, issueCount: 0, entries: names.map((name) => ({ name, status: "enabled", management: { reference: `${agent}:${name}`, scope: "user", effect: "configuration", actions: ["disable", "remove"] } })) }],
    ...extra,
  };
}

it("adds an MCP server with the Agent's CLI, checking the draft first", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.extensions" ? mcpInventory("codex", ["existing"]) : { status: "confirmed", scope: "user", effect: "configuration", inventory: mcpInventory("codex", ["existing", "demo"]) });
  render(<ToolsExtensionsDialog {...props} agents={[agents[1]]} />);
  await screen.findByText("existing");
  fireEvent.click(screen.getByRole("button", { name: "Add MCP server" }));
  const form = within(screen.getByRole("form", { name: "Add an MCP server" }));
  // Codex keeps servers in user settings only: no scope to choose.
  expect(form.queryByLabelText("Save in")).toBeNull();
  fireEvent.change(form.getByLabelText("Name"), { target: { value: "existing" } });
  fireEvent.change(form.getByLabelText("Command"), { target: { value: "npx" } });
  fireEvent.click(form.getByRole("button", { name: "Add server" }));
  expect(form.getByRole("alert").textContent).toBe("existing is already configured. Remove it first, or choose another name.");
  fireEvent.change(form.getByLabelText("Name"), { target: { value: "demo" } });
  fireEvent.change(form.getByLabelText("Arguments"), { target: { value: "-y\n demo-mcp \n\n" } });
  fireEvent.change(form.getByLabelText("Environment variables"), { target: { value: "API_KEY" } });
  fireEvent.click(form.getByRole("button", { name: "Add server" }));
  expect(form.getByRole("alert").textContent).toContain("KEY=value");
  fireEvent.change(form.getByLabelText("Environment variables"), { target: { value: "API_KEY=a=b" } });
  fireEvent.click(form.getByRole("button", { name: "Add server" }));
  await screen.findByText("demo");
  expect(callAgentd).toHaveBeenCalledWith("agent.mcp.add", { agent: "codex", workspacePath: "/project", sessionId: undefined, name: "demo", server: { type: "stdio", command: "npx", args: ["-y", "demo-mcp"], env: [{ name: "API_KEY", value: "a=b" }] }, scope: "user" });
  expect(screen.queryByRole("form", { name: "Add an MCP server" })).toBeNull();
  expect(screen.getByRole("status").textContent).toContain("Add demo · Change confirmed by the Agent.");
});

it("gives Claude's URL servers headers and a scope, and keeps a refused draft", async () => {
  let reads = 0;
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "agent.mcp.add") throw new Error("The Agent did not add the server.");
    reads += 1;
    return mcpInventory("claude", []);
  });
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  fireEvent.click(within(await screen.findByRole("region", { name: "MCP servers" })).getByRole("button", { name: "Add MCP server" }));
  const form = within(screen.getByRole("form", { name: "Add an MCP server" }));
  fireEvent.change(form.getByLabelText("Name"), { target: { value: "remote" } });
  fireEvent.change(form.getByLabelText("Type"), { target: { value: "http" } });
  fireEvent.change(form.getByLabelText("URL"), { target: { value: "example.com/mcp" } });
  fireEvent.click(form.getByRole("button", { name: "Add server" }));
  expect(form.getByRole("alert").textContent).toContain("http:// or https://");
  fireEvent.change(form.getByLabelText("URL"), { target: { value: "https://example.com/mcp" } });
  fireEvent.change(form.getByLabelText("Headers"), { target: { value: "Authorization: Bearer x" } });
  expect((form.getByLabelText("Save in") as HTMLSelectElement).value).toBe("local");
  fireEvent.change(form.getByLabelText("Save in"), { target: { value: "project" } });
  fireEvent.click(form.getByRole("button", { name: "Add server" }));
  await screen.findByText(/Operation not confirmed/);
  expect(callAgentd).toHaveBeenCalledWith("agent.mcp.add", expect.objectContaining({ name: "remote", server: { type: "http", url: "https://example.com/mcp", headers: [{ name: "Authorization", value: "Bearer x" }] }, scope: "project" }));
  // The state is read again once; the draft stays to correct and resend.
  expect(reads).toBe(2);
  expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("remote");
  expect(vi.mocked(callAgentd).mock.calls.filter(([method]) => method === "agent.mcp.add")).toHaveLength(1);
});

it("does not add blind to an Agent that would replace a server it could not list", async () => {
  vi.mocked(callAgentd).mockImplementation(async () => mcpInventory("codex", [], {}, "error"));
  render(<ToolsExtensionsDialog {...props} agents={[agents[1]]} />);
  fireEvent.click(within(await screen.findByRole("region", { name: "MCP servers" })).getByRole("button", { name: "Add MCP server" }));
  const form = within(screen.getByRole("form", { name: "Add an MCP server" }));
  expect(form.getByRole("status").textContent).toContain("could not be read");
  expect((form.getByRole("button", { name: "Add server" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(form.getByLabelText("Type"), { target: { value: "http" } });
  expect(form.queryByLabelText("Headers")).toBeNull();
  expect(form.getByText("This Agent's CLI takes no headers for a URL server.")).toBeTruthy();
});

it("asks in place before removing a configured server", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.extensions" ? mcpInventory("codex", ["demo"]) : { status: "confirmed", scope: "user", effect: "configuration", inventory: mcpInventory("codex", []) });
  render(<ToolsExtensionsDialog {...props} agents={[agents[1]]} />);
  await screen.findByText("demo");
  // Removing is out of the way, in the row's menu, which closes once chosen from.
  expect(screen.queryByRole("menuitem", { name: "Remove demo" })).toBeNull();
  fireEvent.click(more("demo", "Remove"));
  expect(screen.queryByRole("menu")).toBeNull();
  const confirm = within(screen.getByRole("group", { name: "Remove demo" }));
  expect(confirm.getByText(/Remove demo from User settings\?/)).toBeTruthy();
  fireEvent.click(confirm.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("group", { name: "Remove demo" })).toBeNull();
  expect(callAgentd).toHaveBeenCalledTimes(1);
  fireEvent.click(more("demo", "Remove"));
  fireEvent.click(within(screen.getByRole("group", { name: "Remove demo" })).getByRole("button", { name: "Remove" }));
  await screen.findByText("The Agent reported an empty list.");
  expect(callAgentd).toHaveBeenCalledWith("agent.extension.apply", { agent: "codex", workspacePath: "/project", sessionId: undefined, kind: "mcp_servers", reference: "codex:demo", action: "remove" });
  expect(screen.getByRole("status").textContent).toContain("Remove demo · Change confirmed by the Agent.");
});

it("names the configuration a live conversation's server is removed from", async () => {
  const live: AgentExtensions = { ...mcpInventory("claude", []), sessionId: "live" as never, sections: [{ kind: "mcp_servers", status: "ready", source: "Claude Code mcp_status", truncated: false, issueCount: 0, entries: [{ name: "demo", status: "connected", management: { reference: "claude:demo", scope: "conversation", effect: "conversation", actions: ["disable", "reconnect", "remove"], removesFrom: "project" } }] }] };
  vi.mocked(callAgentd).mockImplementation(async () => live);
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} liveSession={{ agent: "claude", id: "live" }} />);
  await screen.findByText("demo");
  expect(screen.getByText("Current conversation")).toBeTruthy();
  about();
  expect(screen.getByText("Updates the connection in this conversation.")).toBeTruthy();
  // Connected, as its switch says; reconnecting is with removing, in the menu.
  expect(screen.queryByText("Connected")).toBeNull();
  expect(enabled("demo").checked).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "More for demo" }));
  expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Reconnect", "Remove"]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Remove demo" }));
  expect(screen.getByText(/Remove demo from Project settings\?/)).toBeTruthy();
});

function pluginInventory(agent: AgentKind, installed: string[]): AgentExtensions {
  return {
    agent, workspacePath: "/project" as never, browserBridge: false, pluginCatalog: true,
    sections: [{ kind: "plugins", status: "ready", source: "CLI plugin list", truncated: false, issueCount: 0, entries: installed.map((name) => ({ name, status: "installed", management: { reference: `${agent}:${name}`, scope: "user", effect: "configuration", actions: ["update", "remove"] } })) }],
  };
}

function catalog(agent: AgentKind, extra: Partial<PluginCatalog> = {}): PluginCatalog {
  return {
    agent, workspacePath: "/project" as never, status: "ready", total: 2, installScopes: agent === "claude" ? ["user", "project", "local"] : [], addsMarketplaces: true,
    marketplaces: [{ name: "fixture", source: "/markets/fixture", removable: true, removalUninstalls: agent === "grok" }, { name: "official", displayName: "Official", removable: false, removalUninstalls: false }],
    plugins: [
      { id: "sample@fixture", name: "sample", marketplace: "fixture", installed: true, featured: false, components: [] },
      { id: "extra@fixture", name: "extra", marketplace: "fixture", version: "1.0.0", description: "Extra fixture plugin", category: "Testing", installed: false, featured: true, components: ["hooks", "mcp"], installCount: 1200 },
    ],
    ...extra,
  };
}

function pluginMock(agent: AgentKind, response: Partial<ApplyExtensionActionResponse> = {}) {
  let installed = false;
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "agent.extensions") return pluginInventory(agent, installed ? ["sample", "extra"] : ["sample"]);
    if (method === "agent.plugins.catalog") return catalog(agent);
    if (method === "agent.plugin.install") { installed = true; return { status: "confirmed", scope: "user", effect: "configuration", inventory: pluginInventory(agent, ["sample", "extra"]), ...response }; }
    if (method === "agent.plugin.marketplace") return { status: "confirmed", scope: "user", effect: "configuration", inventory: pluginInventory(agent, ["sample"]) };
    if (method === "agent.extension.apply") return { status: "confirmed", scope: "user", effect: "configuration", inventory: pluginInventory(agent, []) };
    throw new Error(`unexpected ${method}`);
  });
}

async function openCatalog() {
  await screen.findByText("sample");
  fireEvent.click(screen.getByRole("button", { name: "Browse plugins" }));
  return within(await screen.findByRole("region", { name: "Plugin catalog" }));
}

it("browses the catalog and asks before installing, saying what a plugin runs", async () => {
  pluginMock("grok");
  render(<ToolsExtensionsDialog {...props} agents={[{ ...agents[0], id: "grok", name: "Grok Build" }]} />);
  const panel = await openCatalog();
  await panel.findByText("extra");
  expect(panel.getByText("Testing · 1,200 installs")).toBeTruthy();
  expect(panel.getByText("Brings hooks, MCP servers.")).toBeTruthy();
  expect(panel.getByText("Featured")).toBeTruthy();
  // Installed plugins offer no install.
  expect(panel.queryByRole("button", { name: "Install sample" })).toBeNull();
  fireEvent.click(panel.getByRole("button", { name: "Install extra" }));
  const confirm = within(panel.getByRole("group", { name: "Install extra" }));
  expect(confirm.getByText(/Install only plugins you trust/)).toBeTruthy();
  expect(callAgentd).not.toHaveBeenCalledWith("agent.plugin.install", expect.anything());
  fireEvent.click(confirm.getByRole("button", { name: "Install" }));
  await screen.findByText(/Install extra/);
  expect(callAgentd).toHaveBeenCalledWith("agent.plugin.install", { agent: "grok", workspacePath: "/project", sessionId: undefined, plugin: "extra@fixture", scope: undefined });
  expect(screen.getByText(/Install extra/).closest("[role=status]")?.textContent).toContain("Change confirmed by the Agent.");
  // The catalog is read again; it has the page until it is closed.
  await waitFor(() => expect(vi.mocked(callAgentd).mock.calls.filter(([method]) => method === "agent.plugins.catalog").length).toBeGreaterThan(1));
  expect(screen.queryByRole("button", { name: "More for extra" })).toBeNull();
  expect(screen.getByRole("button", { name: "Plugins 2" })).toBeTruthy();
  fireEvent.click(panel.getByRole("button", { name: "Close" }));
  // The installed list is back, and the new plugin can be uninstalled.
  expect(screen.queryByRole("region", { name: "Plugin catalog" })).toBeNull();
  expect(more("extra", "Uninstall")).toBeTruthy();
});

it("searches on the service and installs a Claude Code plugin where it is asked", async () => {
  pluginMock("claude");
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  const panel = await openCatalog();
  await panel.findByText("extra");
  fireEvent.change(panel.getByRole("searchbox", { name: "Search plugins" }), { target: { value: "  extra tools " } });
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugins.catalog", expect.objectContaining({ query: "extra tools", limit: 50 })));
  fireEvent.click(panel.getByRole("button", { name: "Install extra" }));
  const confirm = within(panel.getByRole("group", { name: "Install extra" }));
  fireEvent.change(confirm.getByRole("combobox"), { target: { value: "project" } });
  fireEvent.click(confirm.getByRole("button", { name: "Install" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugin.install", expect.objectContaining({ plugin: "extra@fixture", scope: "project" })));
});

/** Claude Code 2.1.284 installs some plugins by running a command its
 * marketplace declares; it shows the command and runs it once accepted. */
it("shows the command a plugin's install runs, and installs only once it is accepted", async () => {
  const command = { command: "sh ./make.sh", sha256: "a".repeat(64), kind: "install" as const, changed: false };
  let accepted: unknown;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    const params = raw as { acceptCommand?: string };
    if (method === "agent.extensions") return pluginInventory("claude", accepted ? ["sample", "extra"] : ["sample"]);
    if (method === "agent.plugins.catalog") return catalog("claude", { plugins: [catalog("claude").plugins[0], { ...catalog("claude").plugins[1], runsCommand: "sh ./make.sh" }] });
    if (method === "agent.plugin.install") {
      if (!params.acceptCommand) return { status: "unconfirmed", scope: "user", effect: "configuration", inventory: pluginInventory("claude", ["sample"]), commandToAccept: command };
      accepted = params.acceptCommand;
      return { status: "confirmed", scope: "user", effect: "configuration", inventory: pluginInventory("claude", ["sample", "extra"]) };
    }
    throw new Error(`unexpected ${method}`);
  });
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  const panel = await openCatalog();
  fireEvent.click(await panel.findByRole("button", { name: "Install extra" }));
  // Named before anything is asked of the Agent.
  const confirm = within(panel.getByRole("group", { name: "Install extra" }));
  expect(confirm.getByText("Installing it runs this command on this computer:")).toBeTruthy();
  expect(confirm.getByText("sh ./make.sh")).toBeTruthy();
  fireEvent.click(confirm.getByRole("button", { name: "Install" }));
  // The Agent's own words for it, to run or not.
  const accept = within(await panel.findByRole("group", { name: "Run this command and install extra" }));
  expect(accept.getByText("sh ./make.sh")).toBeTruthy();
  expect(accepted).toBeUndefined();
  expect(screen.queryByText("Change confirmed by the Agent.")).toBeNull();
  fireEvent.click(accept.getByRole("button", { name: "Run this command and install" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugin.install", expect.objectContaining({ plugin: "extra@fixture", scope: "user", acceptCommand: "a".repeat(64) })));
  expect(await screen.findByText(/Change confirmed by the Agent\./)).toBeTruthy();
});

it("asks for a plugin's settings once it is installed, and saves them", async () => {
  const options = [
    { key: "endpoint", title: "Endpoint", description: "Where it sends things", kind: "text" as const, required: true, sensitive: false },
    { key: "retries", title: "Retries", kind: "number" as const, required: false, sensitive: false, default: "2" },
    { key: "token", title: "Token", kind: "text" as const, required: false, sensitive: true },
  ];
  pluginMock("claude", { options });
  const configure = vi.mocked(callAgentd).getMockImplementation()!;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => method === "agent.plugin.configure"
    ? { agent: "claude", plugin: "extra@fixture", options: [{ ...options[0], value: "https://example.invalid" }, { ...options[1], value: "3" }, options[2]] }
    : configure(method, raw));
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  const panel = await openCatalog();
  fireEvent.click(await panel.findByRole("button", { name: "Install extra" }));
  fireEvent.click(within(panel.getByRole("group", { name: "Install extra" })).getByRole("button", { name: "Install" }));
  const form = within(await panel.findByRole("form", { name: "Settings for extra" }));
  expect(form.getByText("Default: 2")).toBeTruthy();
  expect((form.getByLabelText("Token") as HTMLInputElement).type).toBe("password");
  // A required setting left empty is said, not sent.
  fireEvent.click(form.getByRole("button", { name: "Save settings" }));
  expect(form.getByRole("alert").textContent).toBe("Endpoint is required.");
  fireEvent.change(form.getByLabelText(/Endpoint/), { target: { value: "https://example.invalid" } });
  fireEvent.change(form.getByLabelText("Retries"), { target: { value: "three" } });
  fireEvent.click(form.getByRole("button", { name: "Save settings" }));
  expect(form.getByRole("alert").textContent).toBe("Retries: enter a number.");
  fireEvent.change(form.getByLabelText("Retries"), { target: { value: "3" } });
  fireEvent.change(form.getByLabelText("Token"), { target: { value: "secret" } });
  fireEvent.click(form.getByRole("button", { name: "Save settings" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugin.configure", expect.objectContaining({
    plugin: "extra@fixture", values: { endpoint: "https://example.invalid", retries: "3", token: "secret" },
  })));
  expect(await form.findByText(/Saved\./)).toBeTruthy();
  // The secret is not shown again.
  expect((form.getByLabelText("Token") as HTMLInputElement).value).toBe("");
});

it("opens an installed Claude Code plugin's settings, or says it has none", async () => {
  pluginMock("claude");
  const others = vi.mocked(callAgentd).getMockImplementation()!;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => method === "agent.plugin.options"
    ? { agent: "claude", plugin: "sample@fixture", options: [] }
    : others(method, raw));
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  const panel = await openCatalog();
  fireEvent.click(await panel.findByRole("button", { name: "Settings sample" }));
  expect(await panel.findByText("This plugin has no settings.")).toBeTruthy();
  expect(callAgentd).toHaveBeenCalledWith("agent.plugin.options", expect.objectContaining({ plugin: "sample@fixture" }));
});

it("says why the Agent refused a change, in the reader's words, as the host hands it on", async () => {
  pluginMock("claude");
  const others = vi.mocked(callAgentd).getMockImplementation()!;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    if (method === "agent.plugin.install") throw new Error("remote RPC error -32002: Claude Code did not run the accepted command. Install this plugin from a terminal.");
    return others(method, raw);
  });
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  const panel = await openCatalog();
  fireEvent.click(await panel.findByRole("button", { name: "Install extra" }));
  fireEvent.click(within(panel.getByRole("group", { name: "Install extra" })).getByRole("button", { name: "Install" }));
  expect(await screen.findByText(/Claude Code did not run the accepted command\. Install this plugin from a terminal\./)).toBeTruthy();
});

it("says which apps a Codex plugin still needs connecting, each with where to connect it", async () => {
  pluginMock("codex", { signInNeeded: [{ name: "Fixture App", url: "https://chatgpt.example/apps/fixture" }, { name: "Plain App" }] });
  render(<ToolsExtensionsDialog {...props} agents={[agents[1]]} />);
  const panel = await openCatalog();
  fireEvent.click(await panel.findByRole("button", { name: "Install extra" }));
  fireEvent.click(within(panel.getByRole("group", { name: "Install extra" })).getByRole("button", { name: "Install" }));
  expect(await screen.findByText("Connect these apps to use it:")).toBeTruthy();
  const connect = screen.getByRole("link", { name: "Connect" });
  expect(connect.getAttribute("href")).toBe("https://chatgpt.example/apps/fixture");
  expect(connect.closest("li")?.textContent).toContain("Fixture App");
  // An app without a page is named, with nothing to open.
  expect(screen.getByText("Plain App").closest("li")?.querySelector("a")).toBeNull();
});

it("adds a marketplace and asks before removing one, saying when its plugins go too", async () => {
  pluginMock("grok");
  render(<ToolsExtensionsDialog {...props} agents={[{ ...agents[0], id: "grok", name: "Grok Build" }]} />);
  const panel = await openCatalog();
  await panel.findByText("extra");
  fireEvent.click(panel.getByText("Marketplaces (2)"));
  // Only the user's own marketplace can be removed.
  expect(panel.queryByRole("button", { name: "Remove marketplace official" })).toBeNull();
  fireEvent.click(panel.getByRole("button", { name: "Add marketplace" }));
  expect(panel.getByRole("alert").textContent).toContain("owner/repo");
  fireEvent.change(panel.getByRole("textbox", { name: "Folder, owner/repo or Git URL" }), { target: { value: " owner/repo " } });
  fireEvent.click(panel.getByRole("button", { name: "Add marketplace" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugin.marketplace", { agent: "grok", workspacePath: "/project", sessionId: undefined, change: { type: "add", source: "owner/repo" } }));
  fireEvent.click(await panel.findByRole("button", { name: "Remove marketplace fixture" }));
  const confirm = within(panel.getByRole("group", { name: "Remove marketplace fixture" }));
  expect(confirm.getByText("Remove the marketplace fixture? Its installed plugins are uninstalled too.")).toBeTruthy();
  fireEvent.click(confirm.getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugin.marketplace", expect.objectContaining({ change: { type: "remove", name: "fixture" } })));
});

it("uninstalls an installed plugin after asking, and offers no catalog where there is none", async () => {
  pluginMock("grok");
  const view = render(<ToolsExtensionsDialog {...props} agents={[{ ...agents[0], id: "grok", name: "Grok Build" }]} />);
  await screen.findByText("sample");
  // Installed, as being listed says; updating and uninstalling are in its menu.
  expect(screen.queryByText("Installed")).toBeNull();
  expect(more("sample", "Update")).toBeTruthy();
  fireEvent.click(screen.getByRole("menuitem", { name: "Uninstall sample" }));
  const confirm = within(screen.getByRole("group", { name: "Uninstall sample" }));
  expect(confirm.getByText("Uninstall sample from User settings? Its files are removed from this machine.")).toBeTruthy();
  fireEvent.click(confirm.getByRole("button", { name: "Uninstall" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.extension.apply", expect.objectContaining({ kind: "plugins", reference: "grok:sample", action: "remove" })));
  expect((await screen.findByText(/Uninstall sample/)).textContent).toContain("Uninstall sample");
  view.unmount();
  vi.mocked(callAgentd).mockImplementation(async () => ({ ...pluginInventory("antigravity", ["sample"]), pluginCatalog: undefined }));
  render(<ToolsExtensionsDialog {...props} agents={[{ ...agents[0], id: "antigravity", name: "Antigravity" }]} />);
  await screen.findByText("sample");
  expect(screen.queryByRole("button", { name: "Browse plugins" })).toBeNull();
});

it("shows more of a long catalog up to the service's limit, then points to the search", async () => {
  pluginMock("claude");
  const long = catalog("claude", { total: 900 });
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.plugins.catalog" ? long : pluginInventory("claude", ["sample"]));
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  const panel = await openCatalog();
  await panel.findByText("extra");
  expect(panel.getByText("2 of 900")).toBeTruthy();
  for (const limit of [100, 150, 200]) {
    fireEvent.click(await panel.findByRole("button", { name: "Show more" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugins.catalog", expect.objectContaining({ limit })));
  }
  expect(await panel.findByText("Search to narrow the rest.")).toBeTruthy();
  expect(panel.queryByRole("button", { name: "Show more" })).toBeNull();
});

it("reloads the plugins of the open Claude Code conversation when asked", async () => {
  const live = { ...pluginInventory("claude", ["sample"]), sessionId: "live" as never };
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.plugins.reload" ? { status: "confirmed", scope: "conversation", effect: "conversation", inventory: live } : live);
  const view = render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} liveSession={{ agent: "claude", id: "live" }} />);
  await screen.findByText("sample");
  expect(screen.getByText("Its tools change, so its next turn reads the whole conversation again.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Reload plugins in this conversation" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugins.reload", { agent: "claude", workspacePath: "/project", sessionId: "live" }));
  expect((await screen.findByText(/Reload Plugins/)).closest("[role=status]")?.textContent).toContain("Change confirmed by the Agent.");
  // Without its conversation there is nothing to reload.
  view.unmount();
  vi.mocked(callAgentd).mockImplementation(async () => pluginInventory("claude", ["sample"]));
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  await screen.findByText("sample");
  expect(screen.queryByRole("button", { name: "Reload plugins in this conversation" })).toBeNull();
});

it("signs in to a server in the browser and shows how it ended", async () => {
  const server = (status: string, actions: string[]) => ({ agent: "codex", workspacePath: "/project", browserBridge: false, sections: [{ kind: "mcp_servers", status: "ready", source: "codex mcp list", truncated: false, issueCount: 0,
    entries: [{ name: "linear", status, management: { reference: "codex:linear", scope: "user", effect: "configuration", actions } }] }] } as unknown as AgentExtensions);
  let signedIn = false;
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "agent.extension.apply") return { status: "accepted", scope: "user", effect: "configuration", inventory: server("needs-auth", ["sign_in", "disable", "remove"]), authorizationUrl: "https://auth.example/authorize?state=1" };
    return signedIn ? server("enabled", ["disable", "sign_out", "remove"]) : server("needs-auth", ["sign_in", "disable", "remove"]);
  });
  const open = vi.spyOn(window, "open").mockReturnValue(null);
  render(<ToolsExtensionsDialog {...props} agents={[agents[1]]} />);
  await screen.findByText("linear");
  expect(screen.getByText("Sign-in required")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Sign in linear" }));
  // The Agent waits for the browser, which opens the address it gave.
  expect((await screen.findByText(/Finish signing in in your browser/)).closest("[role=status]")).toBeTruthy();
  expect(open).toHaveBeenCalledWith("https://auth.example/authorize?state=1", "_blank", "noopener");
  expect(screen.getByRole("link", { name: "Open the sign-in page again" }).getAttribute("href")).toBe("https://auth.example/authorize?state=1");
  expect(callAgentd).toHaveBeenCalledWith("agent.extension.apply", expect.objectContaining({ action: "sign_in", reference: "codex:linear" }));
  // Another workspace's sign-in is not this page's.
  act(() => notify({ method: "agent.extension.signIn", params: { agent: "codex", workspacePath: "/other", name: "linear", success: true } }));
  expect(screen.getByText(/Finish signing in/)).toBeTruthy();
  signedIn = true;
  act(() => notify({ method: "agent.extension.signIn", params: { agent: "codex", workspacePath: "/project", name: "linear", success: true } }));
  // Signed in: nothing waits for the person, and signing out is in the row's menu.
  await waitFor(() => expect(screen.queryByRole("button", { name: "Sign in linear" })).toBeNull());
  expect(screen.queryByText("Sign-in required")).toBeNull();
  expect(more("linear", "Sign out")).toBeTruthy();
  expect(screen.getByText(/Signed in\./).closest("[role=status]")).toBeTruthy();
  open.mockRestore();
});

it("says so when a sign-in was not completed", async () => {
  const inventory = { agent: "codex", workspacePath: "/project", browserBridge: false, sections: [{ kind: "mcp_servers", status: "ready", source: "codex mcp list", truncated: false, issueCount: 0,
    entries: [{ name: "linear", status: "needs-auth", management: { reference: "codex:linear", scope: "user", effect: "configuration", actions: ["sign_in"] } }] }] } as unknown as AgentExtensions;
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.extension.apply"
    ? { status: "accepted", scope: "user", effect: "configuration", inventory, authorizationUrl: "https://auth.example/a" } : inventory);
  const open = vi.spyOn(window, "open").mockReturnValue(null);
  render(<ToolsExtensionsDialog {...props} agents={[agents[1]]} />);
  await screen.findByText("linear");
  fireEvent.click(screen.getByRole("button", { name: "Sign in linear" }));
  await screen.findByText(/Finish signing in/);
  act(() => notify({ method: "agent.extension.signIn", params: { agent: "codex", workspacePath: "/project", name: "linear", success: false } }));
  expect((await screen.findByRole("alert")).textContent).toContain("The sign-in was not completed");
  open.mockRestore();
});

it("lists a server's tools on demand", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ agent: "claude", workspacePath: "/project", browserBridge: false, sections: [{ kind: "mcp_servers", status: "ready", source: "mcp_status", truncated: false, issueCount: 0,
    entries: [{ name: "linear", status: "connected", tools: [{ name: "create_issue", description: "Create an issue" }, { name: "search" }] }] }] });
  render(<ToolsExtensionsDialog {...props} agents={[agents[0]]} />);
  await screen.findByText("linear");
  const tools = screen.getByText("2 tools");
  expect(tools.closest("details")?.open).toBe(false);
  fireEvent.click(tools);
  expect(screen.getByText("create_issue").tagName).toBe("CODE");
  expect(screen.getByText("Create an issue")).toBeTruthy();
});

it("asks in place before trusting a hook, saying what it runs and when", async () => {
  const hooks = (status: string, actions: string[]) => ({ agent: "codex", workspacePath: "/project", browserBridge: false, sections: [{ kind: "hooks", status: "ready", source: "Codex hooks/list", truncated: false, issueCount: 0,
    entries: [{ name: "preToolUse", description: "Bash · echo checked", status, scope: "user", management: { reference: "codex:hook", scope: "user", effect: "configuration", actions } }] }] } as unknown as AgentExtensions);
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.extension.apply"
    ? { status: "confirmed", scope: "user", effect: "configuration", inventory: hooks("enabled", ["disable"]) } : hooks("untrusted", ["trust", "disable"]));
  render(<ToolsExtensionsDialog {...props} agents={[agents[1]]} />);
  await screen.findByText("preToolUse");
  expect(screen.getByText("Not trusted")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Trust preToolUse" }));
  const confirm = within(screen.getByRole("group", { name: "Trust preToolUse" }));
  expect(confirm.getByText("Let the Agent run this hook? On preToolUse it runs Bash · echo checked, without asking.")).toBeTruthy();
  expect(callAgentd).not.toHaveBeenCalledWith("agent.extension.apply", expect.anything());
  fireEvent.click(confirm.getByRole("button", { name: "Trust" }));
  await waitFor(() => expect(screen.queryByText("Not trusted")).toBeNull());
  expect(screen.queryByRole("button", { name: "Trust preToolUse" })).toBeNull();
  expect(enabled("preToolUse").checked).toBe(true);
  expect(callAgentd).toHaveBeenCalledWith("agent.extension.apply", expect.objectContaining({ kind: "hooks", action: "trust", reference: "codex:hook" }));
});

it("installs an Antigravity plugin from a folder after asking, and says why a folder was refused", async () => {
  const inventory = { agent: "antigravity", workspacePath: "/project", browserBridge: false, pluginFolder: true, sections: [{ kind: "plugins", status: "ready", source: "Antigravity desktop server", truncated: false, issueCount: 0, entries: [] }] } as unknown as AgentExtensions;
  const refusal = "Antigravity could not install a plugin from that folder. It needs a plugin.json there, with the skills, rules, hooks or MCP servers the plugin brings beside it.";
  vi.mocked(callAgentd).mockImplementation(async (method, params) => {
    if (method !== "agent.plugin.installFolder") return inventory;
    if ((params as { folder: string }).folder === "/home/me/broken") throw new Error(refusal);
    return { status: "confirmed", scope: "user", effect: "configuration", inventory };
  });
  render(<ToolsExtensionsDialog {...props} agents={[{ ...agents[0], id: "antigravity", name: "Antigravity" }]} />);
  await screen.findByRole("region", { name: "Plugins" });
  const field = screen.getByRole("textbox", { name: "Install from a folder" });
  fireEvent.change(field, { target: { value: "relative/plugin" } });
  fireEvent.click(screen.getByRole("button", { name: "Install" }));
  expect(screen.getByRole("alert").textContent).toContain("full path");
  fireEvent.change(field, { target: { value: " /home/me/hello-plugin/ " } });
  fireEvent.click(screen.getByRole("button", { name: "Install" }));
  const confirm = within(screen.getByRole("group", { name: "Install /home/me/hello-plugin/" }));
  expect(confirm.getByText(/Install only plugins you trust/)).toBeTruthy();
  fireEvent.click(confirm.getByRole("button", { name: "Install" }));
  expect((await screen.findByText(/Change confirmed by the Agent/)).textContent).toContain("hello-plugin");
  expect(callAgentd).toHaveBeenCalledWith("agent.plugin.installFolder", { agent: "antigravity", workspacePath: "/project", sessionId: undefined, folder: "/home/me/hello-plugin/" });
  fireEvent.change(screen.getByRole("textbox", { name: "Install from a folder" }), { target: { value: "/home/me/broken" } });
  fireEvent.click(screen.getByRole("button", { name: "Install" }));
  fireEvent.click(within(screen.getByRole("group", { name: "Install /home/me/broken" })).getByRole("button", { name: "Install" }));
  expect((await screen.findByRole("alert")).textContent).toContain("needs a plugin.json");
});

/** Antigravity 2.34's third-party and partner plugins carry a notice of its
 * own: shown whole before anything is installed, and the install is sent as
 * trusted only from there (a-market). */
it("shows Antigravity's notice about a plugin's source and installs it only as trusted", async () => {
  const notice = "This plugin is provided by a third party. Google does not review or endorse it.";
  const antigravity: AgentDescriptor = { id: "antigravity", name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [] };
  const sent: Record<string, unknown>[] = [];
  let carried = true;
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    const params = raw as Record<string, unknown>;
    if (method === "agent.extensions") return pluginInventory("antigravity", ["sample"]);
    if (method === "agent.plugins.catalog") {
      const listed = catalog("antigravity");
      return { ...listed, plugins: [listed.plugins[0], { ...listed.plugins[1], ...(carried ? { trustNotice: notice } : {}) }] };
    }
    if (method === "agent.plugin.install") {
      sent.push(params);
      if (!params.acceptTrust) return { status: "unconfirmed", scope: "user", effect: "configuration", inventory: pluginInventory("antigravity", ["sample"]), trustNotice: notice };
      return { status: "confirmed", scope: "user", effect: "configuration", inventory: pluginInventory("antigravity", ["sample", "extra"]) };
    }
    throw new Error(`unexpected ${method}`);
  });
  const { unmount } = render(<ToolsExtensionsDialog {...props} agents={[antigravity]} />);
  let panel = await openCatalog();
  fireEvent.click(await panel.findByRole("button", { name: "Install extra" }));
  // Carried by the catalog: read before Install, which is the trust.
  const confirm = within(panel.getByRole("group", { name: "Install extra" }));
  expect(confirm.getByText("Antigravity says about this plugin:")).toBeTruthy();
  expect(confirm.getByText(notice)).toBeTruthy();
  fireEvent.click(confirm.getByRole("button", { name: "Trust it and install" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual(expect.objectContaining({ plugin: "extra@fixture", acceptTrust: true }));
  unmount();

  // Said only by the install: nothing installed, the notice asked about in place.
  carried = false;
  sent.length = 0;
  render(<ToolsExtensionsDialog {...props} agents={[antigravity]} />);
  panel = await openCatalog();
  fireEvent.click(await panel.findByRole("button", { name: "Install extra" }));
  fireEvent.click(within(panel.getByRole("group", { name: "Install extra" })).getByRole("button", { name: "Install" }));
  const trust = within(await panel.findByRole("group", { name: "Trust it and install extra" }));
  expect(trust.getByText(notice)).toBeTruthy();
  expect(sent).toEqual([expect.not.objectContaining({ acceptTrust: true })]);
  fireEvent.click(trust.getByRole("button", { name: "Trust it and install" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toEqual(expect.objectContaining({ plugin: "extra@fixture", acceptTrust: true }));
});

/** Antigravity 2.34 copies another Agent's installed plugins (`agy plugin
 * import claude|gemini`): asked about in place, then sent as one import. */
it("imports Antigravity's plugins from the Agents it names, once asked", async () => {
  const antigravity: AgentDescriptor = { id: "antigravity", name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [] };
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "agent.extensions") return { ...pluginInventory("antigravity", ["sample"]), pluginImportSources: ["claude", "gemini"] };
    if (method === "agent.plugin.import") return { status: "confirmed", scope: "user", effect: "configuration", inventory: { ...pluginInventory("antigravity", ["sample", "imported"]), pluginImportSources: ["claude", "gemini"] } };
    throw new Error(`unexpected ${method}`);
  });
  render(<ToolsExtensionsDialog {...props} agents={[antigravity]} />);
  await screen.findByText("sample");
  const group = within(screen.getByRole("group", { name: "Import plugins from another Agent" }));
  fireEvent.click(group.getByRole("button", { name: "Import from Claude Code" }));
  const ask = within(screen.getByRole("group", { name: "Import from Claude Code" }));
  expect(ask.getByText("Copies the plugins Claude Code has installed into Antigravity's own plugins on this computer.")).toBeTruthy();
  expect(vi.mocked(callAgentd).mock.calls.some(([method]) => method === "agent.plugin.import")).toBe(false);
  fireEvent.click(ask.getByRole("button", { name: "Import" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.plugin.import", { agent: "antigravity", workspacePath: "/project", sessionId: undefined, source: "claude" }));
});
