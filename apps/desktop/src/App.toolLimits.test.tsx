// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import { agentRow as menuRow, agentTrigger, closeStartMenu, openStartSetting, startRowIds, startTags, startValue } from "./startMenu.test.helpers";
import { CLAUDE_BUILTIN_TOOLS } from "./ToolLimitsDialog";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: api.listen,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

/** Each Agent with its own approval modes, its default (full access) first, as the service lists them. */
const listed = (id: AgentKind, name: string, modes: [string, string][], transport?: string) => ({
  id, name, available: true, capabilities: ["launch_permission_mode"], models: [], reasoningEfforts: [],
  permissionModes: modes.map(([value, label]) => ({ value, name: label })),
  ...(transport ? { transports: [{ id: transport, name: transport, available: true, preferred: true, description: "" }] } : {}),
}) as unknown as AgentDescriptor;
const AGENTS = [
  listed("codex", "Codex", [["agent-full-access", "Full access"], ["agent", "Approve for me"], ["read-only", "Ask for approval"]], "native"),
  listed("claude", "Claude Code", [["bypassPermissions", "Bypass permissions"], ["default", "Default"]], "native"),
  listed("antigravity", "Antigravity", [["full-access", "Full access"], ["ask", "Ask"]]),
  listed("grok", "Grok Build", [["always-approve", "Full access"], ["ask", "Ask"]]),
  listed("muse", "Muse Code", [["full-access", "Full access"], ["onRequest", "On request"]], "msp"),
];

let preferred: AgentKind = "codex";
let created = 0;
const creations = () => api.call.mock.calls.filter(([method]) => method === "session.create").map(([, params]) => params as Record<string, unknown>);

beforeEach(() => {
  localStorage.clear();
  // Each Agent's full-access default already accepted once (dangerousConfig.ts), so a start is not asked about it.
  localStorage.setItem("synchord.defaultFullAccessAccepted.v1", JSON.stringify(["codex:agent-full-access", "claude:bypassPermissions", "antigravity:full-access", "grok:always-approve", "muse:full-access"]));
  vi.clearAllMocks();
  created = 0;
  preferred = "codex";
  Element.prototype.scrollIntoView = () => undefined;
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "agent.list") return { agents: AGENTS };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: preferred, hiddenBuiltinAgents: [], builtinAgentOrder: AGENTS.map((agent) => agent.id) },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [] };
    if (method === "agent.startOptions") return { options: [] };
    if (method === "session.create") {
      created += 1;
      const agent = AGENTS.find((each) => each.id === params.agent)!;
      return { agent: { id: agent.id, name: agent.name, version: "test", protocolVersion: 1 }, openedExisting: false, nativeResumed: false, interruptedTurn: false, pendingApprovalsDropped: false,
        snapshot: { sessionId: `created-${created}`, workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 0, configOptions: [], commands: [], turns: [] } };
    }
    if (method === "session.events") return { events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "git.status") return { repository: false, revision: "fixture", changes: [] };
    if (method === "session.skills") return { sessionId: params.sessionId, entries: [], supportsSteering: false };
    if (method === "review.list") return { reviews: [] };
    if (method === "run.list") return { runs: [] };
    if (method === "schedule.list") return { tasks: [], activeRuns: [] };
    if (method === "session.feedback.list") return { revision: 1, drafts: [] };
    if (method === "settings.update" || method === "session.focus" || method === "session.update") return params;
    return {};
  });
});
afterEach(cleanup);

const agentRow = (agent: AgentKind) => menuRow(agent)!;
/** The tools' row beside the Agent pointed at, its options open beside it. */
const toolsList = () => openStartSetting("tool_limits", "Tools");
/** The tools' option chosen: its name, and what it says of them in its title. */
async function chosenLimit(name: string, about: string) {
  const option = within(await toolsList()).getByRole("option", { name, selected: true });
  expect(option.title).toBe(`${name}\n${about}`);
}
/** The start page's approval control, and one of its modes. */
function chooseStartMode(name: string) {
  fireEvent.click(document.querySelector<HTMLButtonElement>(".new-conversation .composer-mode-trigger")!);
  fireEvent.click(screen.getByRole("button", { name: new RegExp(`^${name}`) }));
}
/** The "Limit…" row beside the Agent pointed at ("N limited…" once chosen), and the dialog it opens. */
async function openLimits(agentName: string) {
  fireEvent.click(within(await toolsList()).getByRole("option", { name: /^(Limit…|\d+ limited…)/ }));
  // The menu closes for the dialog.
  expect(screen.queryByRole("listbox", { name: "Tools" })).toBeNull();
  return within(screen.getByRole("dialog", { name: `Tools ${agentName} can use` }));
}
/** Starts the conversation, the given one of this test. */
const start = async (count: number) => {
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  await waitFor(() => expect(creations()).toHaveLength(count));
};

/**
 * One "Limit…" row beside each
 * Agent whose service takes limits, a dialog of its own fields behind it; the
 * button names how many; sent with the next conversation alone.
 */
it("limits Codex's web search for the next conversation alone, from a list under its appended prompt beside it", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  // Every Agent's row has a panel: each one has something chosen before it starts.
  for (const agent of AGENTS) expect(agentRow(agent.id).querySelector(".agent-picker-beside-hint")).not.toBeNull();
  // Its appended prompt first, then its tools: chosen before it starts.
  await waitFor(() => expect(startRowIds()).toEqual(["append_prompt", "tool_limits"]));
  expect(screen.getAllByText("Chosen before it starts")).toHaveLength(1);
  expect(startValue("tool_limits")).toBe("All available");
  const tools = await toolsList();
  expect(within(tools).getByRole("option", { name: "All available", selected: true })).toBeTruthy();
  expect(within(tools).getByRole("option", { name: "Limit…" }).getAttribute("title")).toBe("Limit…\nWeb search off, cached only or live");
  const dialog = await openLimits("Codex");
  const search = dialog.getByLabelText("Web search") as HTMLSelectElement;
  expect(search.value).toBe("");
  // Codex starts in full access here: its cached search is held back, and the dialog says why.
  expect((dialog.getByRole("option", { name: "Cached only" }) as HTMLOptionElement).disabled).toBe(true);
  expect(dialog.getByRole("note").textContent).toBe("Cached only needs a permission mode with a sandbox, and this is Full access: choose a sandboxed mode under the box first.");
  fireEvent.change(search, { target: { value: "disabled" } });
  expect(dialog.getByText("No web search in this conversation")).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(agentTrigger()?.textContent).toBe("Codex");
  expect(startTags()).toEqual(["1 tool limited"]);
  fireEvent.click(agentTrigger()!);
  await chosenLimit("1 limited…", "Web search: Off");
  closeStartMenu();
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "codex", toolRestrictions: { webSearchMode: "disabled" } });

  // The next one has all of them again.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(agentTrigger()?.textContent).toBe("Codex");
  await start(2);
  expect(creations()[1]).not.toHaveProperty("toolRestrictions");
});

/**
 * Codex as Claude Code: words added after its own instructions, written in a
 * dialog from the panel beside it, sent with the next conversation alone.
 */
it("adds the words written beside Codex to the next conversation alone, and keeps them apart from Claude Code's", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  // Codex's first row.
  await waitFor(() => expect(startRowIds()[0]).toBe("append_prompt"));
  const list = await openStartSetting("append_prompt", "Appended prompt");
  expect(within(list).getByRole("option", { name: "None", selected: true })).toBeTruthy();
  fireEvent.click(within(list).getByRole("option", { name: "Write one…" }));
  const dialog = within(screen.getByRole("dialog", { name: "Appended prompt" }));
  expect(dialog.getByText(/^Added after Codex's own system prompt/)).toBeTruthy();
  // What Antigravity's swarm leaves out is Antigravity's alone.
  expect(dialog.queryByText(/swarm/)).toBeNull();
  fireEvent.change(dialog.getByRole("textbox"), { target: { value: "Answer in English.\nCite files." } });
  fireEvent.click(dialog.getByRole("button", { name: "Use it" }));
  expect(agentTrigger()?.textContent).toBe("Codex");
  expect(startTags()).toEqual(["Appended prompt"]);
  // Beside Claude Code nothing is written: the words are Codex's.
  fireEvent.click(agentTrigger()!);
  fireEvent.focus(agentRow("claude"));
  await waitFor(() => expect(startValue("append_prompt")).toBe("None"));
  fireEvent.focus(agentRow("codex"));
  await waitFor(() => expect(startValue("append_prompt")).toMatch(/^Answer in English\./));
  expect(within(await openStartSetting("append_prompt", "Appended prompt")).getByRole("option", { name: /^Answer in English\./, selected: true })).toBeTruthy();
  closeStartMenu();
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "codex", appendSystemPrompt: "Answer in English.\nCite files." });

  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(agentTrigger()?.textContent).toBe("Codex");
  await start(2);
  expect(creations()[1]).not.toHaveProperty("appendSystemPrompt");
});

it("lets Codex search only its cache in a sandboxed mode, and holds the start while the mode has none", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  chooseStartMode("Approve for me");
  fireEvent.click(agentTrigger()!);
  let dialog = await openLimits("Codex");
  expect((dialog.getByRole("option", { name: "Cached only" }) as HTMLOptionElement).disabled).toBe(false);
  expect(dialog.queryByRole("note")).toBeNull();
  fireEvent.change(dialog.getByLabelText("Web search"), { target: { value: "cached" } });
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));

  // Full access again: the service would refuse the two together, and the start page says why.
  chooseStartMode("Full access");
  const why = "Cached only needs a permission mode with a sandbox, and this is Full access: choose a sandboxed mode under the box first.";
  expect(screen.getByText(why)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Open without a message" }));
  expect(creations()).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "Change the limits…" }));
  dialog = within(screen.getByRole("dialog", { name: "Tools Codex can use" }));
  // What was chosen stays shown, held back until it is changed or the mode is.
  expect((dialog.getByLabelText("Web search") as HTMLSelectElement).value).toBe("cached");
  expect((dialog.getByRole("button", { name: "Use these" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));

  chooseStartMode("Approve for me");
  expect(screen.queryByText(why)).toBeNull();
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "codex", permissionMode: "agent", toolRestrictions: { webSearchMode: "cached" } });
});

it("limits Muse Code's tools with switches beside its Contributor switch, choosing Muse Code with them", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  // Beside Muse Code while Codex is chosen: a choice there picks Muse Code.
  fireEvent.focus(agentRow("muse"));
  await waitFor(() => expect(startRowIds()).toEqual(["contributor", "tool_limits"]));
  const dialog = await openLimits("Muse Code");
  expect(dialog.getAllByRole("switch").map((each) => [each.closest("label")?.querySelector("strong")?.textContent, (each as HTMLInputElement).checked]))
    .toEqual([["Web search and fetch", true], ["Ask you questions", true]]);
  // Its sandbox's network wants a sandboxed mode, and Muse Code's default has none.
  expect((dialog.getByLabelText("Sandbox network") as HTMLSelectElement).disabled).toBe(true);
  expect(dialog.getByRole("note").textContent).toBe("The sandbox's network needs a permission mode with a sandbox, and this is Full access: choose a sandboxed mode under the box first.");
  fireEvent.click(dialog.getByRole("switch", { name: "Web search and fetch" }));
  fireEvent.click(dialog.getByRole("switch", { name: /^Ask you questions/ }));
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));
  expect(agentTrigger()?.textContent).toBe("Muse Code");
  expect(startTags()).toEqual(["2 tools limited"]);
  fireEvent.click(agentTrigger()!);
  await chosenLimit("2 limited…", "No web tools · No questions");
  closeStartMenu();
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "muse" });
  expect(creations()[0].toolRestrictions).toEqual({ disableWebTools: true, disableRequestUserInput: true });
});

it("lets Muse Code's sandbox take a network mode where the conversation starts sandboxed", async () => {
  preferred = "muse";
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  chooseStartMode("On request");
  fireEvent.click(agentTrigger()!);
  const dialog = await openLimits("Muse Code");
  const network = dialog.getByLabelText("Sandbox network") as HTMLSelectElement;
  expect(network.disabled).toBe(false);
  expect(dialog.queryByRole("note")).toBeNull();
  fireEvent.change(network, { target: { value: "restricted" } });
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));
  expect(startTags()).toEqual(["1 tool limited"]);
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "muse", permissionMode: "onRequest", toolRestrictions: { sandboxNetwork: "restricted" } });
});

/**
 * Antigravity's appended prompt is its one row: its language server has no
 * list of its tools to limit. The row is beside it though its folder has no
 * agents of its own.
 */
it("adds the words written beside Antigravity, with no tool limits to choose", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  // Beside Antigravity while Codex is chosen: a choice there picks Antigravity.
  fireEvent.focus(agentRow("antigravity"));
  await waitFor(() => expect(startRowIds()).toEqual(["append_prompt"]));
  expect(startValue("append_prompt")).toBe("None");
  // Written in the dialog Codex's and Claude Code's are.
  fireEvent.click(within(await openStartSetting("append_prompt", "Appended prompt")).getByRole("option", { name: "Write one…" }));
  const words = within(screen.getByRole("dialog", { name: "Appended prompt" }));
  expect(words.getByText(/^Added after Antigravity's own system prompt/)).toBeTruthy();
  expect(words.getByText("Subagents that Antigravity's multi-agent swarm starts do not get it; its other subagents do.")).toBeTruthy();
  fireEvent.change(words.getByRole("textbox"), { target: { value: "Answer in English.\nRead AGENTS.md first." } });
  fireEvent.click(words.getByRole("button", { name: "Use it" }));
  expect(agentTrigger()?.textContent).toBe("Antigravity");
  expect(startTags()).toEqual(["Appended prompt"]);

  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "antigravity", appendSystemPrompt: "Answer in English.\nRead AGENTS.md first." });
  expect(creations()[0]).not.toHaveProperty("toolRestrictions");
  // Full access: none named is its default.
  expect([undefined, "full-access"]).toContain(creations()[0].permissionMode);

  // The next one has none again.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  expect(agentTrigger()?.textContent).toBe("Antigravity");
  await start(2);
  expect(creations()[1]).not.toHaveProperty("appendSystemPrompt");
});

it("gives Claude Code only the built-in tools left checked and denies the names written, or all of them again", async () => {
  preferred = "claude";
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  let dialog = await openLimits("Claude Code");
  // Its built-in tools as Claude Code reports them, all of them checked.
  const boxes = dialog.getAllByRole("checkbox") as HTMLInputElement[];
  expect(boxes.map((box) => box.closest("label")?.querySelector("strong")?.textContent)).toEqual([...CLAUDE_BUILTIN_TOOLS]);
  expect(boxes.every((box) => box.checked)).toBe(true);
  fireEvent.click(dialog.getByRole("checkbox", { name: /^WebFetch/ }));
  fireEvent.click(dialog.getByRole("checkbox", { name: /^WebSearch/ }));
  const denied = dialog.getByLabelText("Also deny (names or wildcards, separated by commas)");
  // A permission rule is not a name the service takes: said in place, and nothing is used.
  fireEvent.change(denied, { target: { value: "Bash(git:*)" } });
  expect(dialog.getByRole("alert").textContent).toBe("Use names of letters, digits and _ - . : * that do not start with -: at most 64, of up to 128 characters each.");
  expect((dialog.getByRole("button", { name: "Use these" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(denied, { target: { value: "mcp__*, mcp__github__*" } });
  expect(dialog.queryByRole("alert")).toBeNull();
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));
  expect(startTags()).toEqual(["4 tools limited"]);

  // Opened again, it shows what was chosen.
  fireEvent.click(agentTrigger()!);
  expect(startValue("tool_limits")).toBe("4 tools limited");
  await chosenLimit("4 limited…", "Without WebFetch, WebSearch · Denied: mcp__*, mcp__github__*");
  dialog = await openLimits("Claude Code");
  expect((dialog.getByRole("checkbox", { name: /^WebFetch/ }) as HTMLInputElement).checked).toBe(false);
  expect((dialog.getByLabelText("Also deny (names or wildcards, separated by commas)") as HTMLInputElement).value).toBe("mcp__*, mcp__github__*");
  fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "claude", toolRestrictions: {
    allowTools: CLAUDE_BUILTIN_TOOLS.filter((tool) => tool !== "WebFetch" && tool !== "WebSearch"), disallowTools: ["mcp__*", "mcp__github__*"] } });

  // All of them: the row says so and nothing is sent.
  fireEvent.click(screen.getAllByRole("button", { name: /^New session/ })[0]);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  dialog = await openLimits("Claude Code");
  for (const box of dialog.getAllByRole("checkbox")) fireEvent.click(box);
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));
  expect(startTags()).toEqual([`${CLAUDE_BUILTIN_TOOLS.length} tools limited`]);
  fireEvent.click(agentTrigger()!);
  await chosenLimit(`${CLAUDE_BUILTIN_TOOLS.length} limited…`, "No built-in tools");
  fireEvent.click(within(await toolsList()).getByRole("option", { name: "All available" }));
  expect(startTags()).toEqual([]);
  closeStartMenu();
  await start(2);
  expect(creations()[1]).not.toHaveProperty("toolRestrictions");
});

/**
 * Claude Code's tools as its installed version reports them (`agent.list`'s
 * `builtinTools`, measured per version): the known ones in their order, a
 * new one after them, one it lacks not listed; the count beside it, the
 * dialog and what is sent read the one list. Without one, Synchord's own,
 * and the dialog says so.
 */
it("lists Claude Code's tools as its installed version reports them, and Synchord's own list where it reported none", async () => {
  preferred = "claude";
  const measured = AGENTS.map((each) => each.id === "claude" ? { ...each, builtinTools: { version: "2.1.330 (Claude Code)", tools: ["Task", "Bash", "Glob", "Read", "Edit", "Write"] } } : each);
  const original = api.call.getMockImplementation()!;
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "agent.list" ? { agents: measured } : original(method, params));
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  let dialog = await openLimits("Claude Code");
  const names = () => dialog.getAllByRole("checkbox").map((box) => box.closest("label")?.querySelector("strong")?.textContent);
  expect(names()).toEqual(["Read", "Edit", "Write", "Bash", "Task", "Glob"]);
  // A tool new in this version has no words of Synchord's: its name alone.
  expect(dialog.getByRole("checkbox", { name: "Glob" }).closest("label")?.querySelector("small")).toBeNull();
  expect(dialog.queryByText(/did not say which tools/)).toBeNull();
  fireEvent.click(dialog.getByRole("checkbox", { name: "Glob" }));
  fireEvent.click(dialog.getByRole("checkbox", { name: /^Bash/ }));
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));
  expect(startTags()).toEqual(["2 tools limited"]);
  fireEvent.click(agentTrigger()!);
  await chosenLimit("2 limited…", "Without Bash, Glob");
  closeStartMenu();
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "claude", toolRestrictions: { allowTools: ["Read", "Edit", "Write", "Task"] } });
  cleanup();

  // Not measured: the list of the version Synchord knows, said to be that.
  const unmeasured = AGENTS.map((each) => each.id === "claude" ? { ...each, builtinTools: { tools: [], unavailable: "Claude Code did not report its version, so its built-in tools were not measured" } } : each);
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "agent.list" ? { agents: unmeasured } : original(method, params));
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  dialog = await openLimits("Claude Code");
  expect(names()).toEqual([...CLAUDE_BUILTIN_TOOLS]);
  expect(dialog.getByText(/Claude Code did not say which tools its installed version has, so these are the ones version 2\.1\.329 has\./)).toBeTruthy();
});

it("limits Grok Build's subagents, its web search staying the list beside it", async () => {
  preferred = "grok";
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(agentTrigger()!);
  await waitFor(() => expect(startRowIds()).toContain("web_search"));
  const dialog = await openLimits("Grok Build");
  // One switch: its web search is not asked twice.
  expect(dialog.getAllByRole("switch")).toHaveLength(1);
  expect(dialog.queryByText(/Web search/)).toBeNull();
  fireEvent.click(dialog.getByRole("switch", { name: /^Subagents/ }));
  fireEvent.click(dialog.getByRole("button", { name: "Use these" }));
  expect(startTags()).toEqual(["1 tool limited"]);
  await start(1);
  expect(creations()[0]).toMatchObject({ agent: "grok", toolRestrictions: { disableSubagents: true } });
  expect(creations()[0]).not.toHaveProperty("webSearch");
});
