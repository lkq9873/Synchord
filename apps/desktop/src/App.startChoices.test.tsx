// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { CreateSessionResponse } from "./generated/CreateSessionResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { agentTrigger, closeStartMenu, openStartMenu, openStartSetting, resetStartTag, startOptions, startPanel, startRow, startRowIds, startTag, startTags, startValue } from "./startMenu.test.helpers";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn(), pick: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  pickWorkspacePath: api.pick,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: api.listen,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const claude: AgentDescriptor = {
  id: "claude", name: "Claude Code", available: true, capabilities: ["launch_permission_mode"], models: [], reasoningEfforts: [],
  permissionModes: [{ value: "default", name: "Default" }, { value: "plan", name: "Plan" }],
  // Its one route, listed as the service lists it: the start page asks on it.
  transports: [{ id: "native", name: "Claude Code stream JSON", available: true, preferred: true, description: "" }] as unknown as AgentDescriptor["transports"],
};

/** The folder's own agents and styles, as `agent.startOptions` reads them. */
const catalog: SessionConfigOption[] = [
  { id: "agent_variant", name: "Agent", category: "behavior", currentValue: "", changeBehavior: "new_session",
    choices: [{ value: "", name: "Default", description: "Use Claude Code's configured agent." }, { value: "reviewer", name: "reviewer" }, { value: "planner", name: "planner" }] },
  { id: "output_style", name: "Output style", category: "behavior", currentValue: "default", changeBehavior: "live",
    choices: [{ value: "default", name: "Default" }, { value: "Concise", name: "Concise" }] },
];

function saved(id: string): DurableSession {
  return { sessionId: id, workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "claude", agentVersion: "test", transport: "native",
    title: "", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
}

let state: GetDurableStateResponse;
let created = 0;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  created = 0;
  state = {
    schemaVersion: 1,
    settings: { preferredAgent: "claude", hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex", "antigravity", "grok", "muse"] },
    projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }],
    sessions: [],
  };
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: [claude] };
    if (method === "state.snapshot") return state;
    if (method === "agent.startOptions") return { options: catalog };
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method === "session.create") {
      created += 1;
      const item = saved(`created-${created}`);
      state = { ...state, sessions: [...state.sessions, item] };
      const choices = params.startChoices as { agentVariant?: string; outputStyle?: string } | undefined;
      // The conversation's own controls: its agent and its style as it started.
      const configOptions = catalog.map((option) => option.id === "agent_variant" ? { ...option, currentValue: choices?.agentVariant ?? "" }
        : { ...option, currentValue: choices?.outputStyle ?? "default" });
      return { agent: { id: "claude", name: "Claude Code", version: "test", protocolVersion: 1 }, openedExisting: false, nativeResumed: false, interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId: item.sessionId, workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions, commands: [], turns: [] } } satisfies CreateSessionResponse;
    }
    if (method === "session.setConfigOption") {
      return { configOptions: catalog.map((option) => option.id === params.configId ? { ...option, currentValue: params.value as string } : { ...option, currentValue: option.id === "agent_variant" ? "reviewer" : option.currentValue }) };
    }
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

/** The mode controls under a box: the approval mode alone. */
const triggerLabels = (scope: string) => [...document.querySelectorAll<HTMLButtonElement>(`${scope} .composer-mode-trigger`)].map((button) => button.textContent);
/** The Agent menu opened on Claude Code, its agents beside its agent's row once they are read. */
const openAgents = () => openStartMenu("agent_variant", "Claude Code's agent");
/** Claude Code's style, a row of the model menu with its styles beside it. */
function openStyle(scope: string) {
  fireEvent.click(document.querySelector<HTMLButtonElement>(`${scope} .composer-config-trigger`)!);
  fireEvent.mouseEnter(screen.getByRole("button", { name: /^Output style/ }));
  return screen.getByRole("listbox", { name: "Output style" });
}
const modelMenuLabel = (scope: string) => document.querySelector<HTMLButtonElement>(`${scope} .composer-config-trigger`)?.textContent;

/**
 * The agent is settled once the conversation
 * begins, like the Agent and the folder; the style can change. The agent is chosen beside Claude Code in the Agent menu, not
 * in a chip of its own above the box. The style is a row of the model menu, on the start page and in the conversation alike, so under the
 * box there is the approval mode alone. A new conversation starts on the
 * default agent again.
 */
it("chooses Claude Code's agent beside it in the Agent menu and its style in the model menu, and keeps only the style in the conversation", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.startOptions", { agent: "claude", transport: "native", workspacePath: "/projects/alpha" }));
  await waitFor(() => expect(modelMenuLabel(".new-conversation")).toBe("Default"));
  expect(triggerLabels(".new-conversation")).toEqual(["Default"]);
  // No chip of its own above the box, no tag under it: the Agent's button names the Agent alone.
  expect(document.querySelector(".new-conversation-place-row .start-agent")).toBeNull();
  expect(agentTrigger()?.textContent).toBe("Claude Code");
  expect(startTags()).toEqual([]);

  fireEvent.click(agentTrigger()!);
  // Its agent, a plugin directory, an appended prompt and its tools, a row each: all settled as it starts.
  await waitFor(() => expect(startValue("agent_variant")).toBe("Default"));
  expect(startRowIds()).toEqual(["agent_variant", "plugin_dir", "append_prompt", "tool_limits"]);
  expect(within(startPanel()!).getByText("Chosen before it starts")).toBeTruthy();
  expect([startValue("plugin_dir"), startValue("append_prompt"), startValue("tool_limits")]).toEqual(["None", "None", "All available"]);
  expect(startOptions()).toBeNull();
  let panel = await openStartSetting("agent_variant", "Claude Code's agent");
  // One line each, what an agent is in its title.
  expect(within(panel).getByRole("option", { name: "Default agent", selected: true }).title).toBe("Default agent\nUse Claude Code's configured agent.");
  fireEvent.click(within(panel).getByRole("option", { name: "reviewer" }));
  // Its options close, the menu stays open on the row for the next choice.
  expect(startOptions()).toBeNull();
  expect(document.activeElement).toBe(startRow("agent_variant"));
  expect(startValue("agent_variant")).toBe("reviewer");
  expect(startRow("agent_variant")?.querySelector(".model-menu-value.changed")).toBeTruthy();
  expect(agentTrigger()?.textContent).toBe("Claude Code");
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(startPanel()).toBeNull();
  // Under the box, the agent alone, its whole in the tag's title.
  expect(startTags()).toEqual(["reviewer"]);
  expect(startTag("agent_variant")?.title).toBe("Agent: reviewer");
  let styles = openStyle(".new-conversation");
  fireEvent.click(within(styles).getByRole("option", { name: /^Concise/ }));
  expect(modelMenuLabel(".new-conversation")).toBe("Concise");
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "claude", startChoices: { agentVariant: "reviewer", outputStyle: "Concise" } })));

  // In the conversation: the style for the next message; the agent said beside its title, not offered.
  await waitFor(() => expect(document.querySelector(".conversation-panel .composer-config-trigger")).toBeTruthy());
  expect(document.querySelector(".workbench-header .header-agent")?.textContent).toBe("reviewer agent");
  expect(modelMenuLabel(".conversation-panel")).toBe("Concise");
  expect(document.querySelector(".composer-configuration-mode .composer-mode-trigger")).toBeNull();
  styles = openStyle(".conversation-panel");
  expect(screen.queryByRole("option", { name: /^reviewer/ })).toBeNull();
  await act(async () => { fireEvent.click(within(styles).getByRole("option", { name: /^Default/ })); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.setConfigOption", { sessionId: "created-1", configId: "output_style", value: "default" }));

  // A new conversation is on the default agent again: the choice was the last one's.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(agentTrigger()?.textContent).toBe("Claude Code");
  expect(startTags()).toEqual([]);
  panel = await openAgents();
  expect(within(panel).getByRole("option", { name: "Default agent", selected: true })).toBeTruthy();
  // Escape closes the options, then the menu.
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(startOptions()).toBeNull();
  expect(startPanel()).not.toBeNull();
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(startPanel()).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(created).toBe(2));
  expect(api.call.mock.calls.filter(([method]) => method === "session.create").at(-1)?.[1]).not.toHaveProperty("startChoices");
});

it("sends the folder trusted for Claude Code's plugins, chosen under its agents, with the next conversation alone", async () => {
  api.pick.mockResolvedValue("/home/u/claude-plugins/review-kit");
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  const folders = await openStartMenu("plugin_dir", "Plugin directory");
  expect(within(folders).getByRole("option", { name: "None", selected: true })).toBeTruthy();
  // The folder's dialog closes the menu.
  await act(async () => { fireEvent.click(within(folders).getByRole("option", { name: "Choose a folder…" })); });
  expect(startPanel()).toBeNull();
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain("Claude Code · Plugin directory");
  await act(async () => { fireEvent.click(within(dialog).getByRole("button", { name: "Trust and use" })); });
  // The folder's name is a tag under the box, and the agent's beside it once one is chosen too.
  expect(agentTrigger()?.textContent).toBe("Claude Code");
  expect(startTags()).toEqual(["review-kit"]);
  expect(startTag("plugin_dir")?.title).toBe("Plugin directory: review-kit");
  fireEvent.click(within(await openAgents()).getByRole("option", { name: "reviewer" }));
  expect(startValue("plugin_dir")).toBe("review-kit");
  closeStartMenu();
  expect(startTags()).toEqual(["reviewer", "review-kit"]);
  // The agent's × puts it back to the default, the folder kept.
  resetStartTag("agent_variant");
  await waitFor(() => expect(startTags()).toEqual(["review-kit"]));
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "claude", pluginDir: "/home/u/claude-plugins/review-kit" })));
  // The next one starts without it.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(agentTrigger()?.textContent).toBe("Claude Code");
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(created).toBe(2));
  expect(api.call.mock.calls.filter(([method]) => method === "session.create").at(-1)?.[1]).not.toHaveProperty("pluginDir");
});

/**
 * Words added after Claude Code's
 * own system prompt are written in a dialog from the panel beside it, its row
 * then their first words; sent with the next conversation alone.
 */
it("adds the words written beside Claude Code to the next conversation alone", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  let list = await openStartMenu("append_prompt", "Appended prompt");
  expect(within(list).getByRole("option", { name: "None", selected: true })).toBeTruthy();
  fireEvent.click(within(list).getByRole("option", { name: "Write one…" }));
  // The menu closes for the dialog.
  expect(startPanel()).toBeNull();
  const dialog = within(screen.getByRole("dialog", { name: "Appended prompt" }));
  const use = dialog.getByRole("button", { name: "Use it" }) as HTMLButtonElement;
  expect(use.disabled).toBe(true);
  fireEvent.change(dialog.getByRole("textbox"), { target: { value: "  Review only; change no file.\nCite files and lines.  " } });
  fireEvent.click(use);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(agentTrigger()?.textContent).toBe("Claude Code");
  expect(startTags()).toEqual(["Appended prompt"]);
  list = await openStartMenu("append_prompt", "Appended prompt");
  expect(within(list).getByRole("option", { name: /^Review only; change no file\./, selected: true })).toBeTruthy();
  closeStartMenu();
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.create", expect.objectContaining({ agent: "claude", appendSystemPrompt: "Review only; change no file.\nCite files and lines." })));

  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(agentTrigger()?.textContent).toBe("Claude Code");
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(created).toBe(2));
  expect(api.call.mock.calls.filter(([method]) => method === "session.create").at(-1)?.[1]).not.toHaveProperty("appendSystemPrompt");
});
