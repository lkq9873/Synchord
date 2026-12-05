// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AgentKind } from "./generated/AgentKind";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamHead } from "./generated/TeamHead";
import { CollaborateMenu } from "./CollaborateMenu";
import { LocaleProvider } from "./locale";
import { TeamMembers, TeamSettingsEditor, TeamSetup } from "./SessionTeamPanel";
import { DEFAULT_TEAM } from "./teamPresentation";

afterEach(() => { cleanup(); vi.clearAllMocks(); });

const NAMES: Record<AgentKind, string> = { codex: "Codex", claude: "Claude Code", grok: "Grok Build", muse: "Muse Code", antigravity: "Antigravity" };
const agents = (["codex", "muse"] as const).map((id) => ({ id, name: NAMES[id] }));
const agentName = (agent: AgentKind) => NAMES[agent];

function head(sessionId: string, status: TeamHead["status"], detail?: string): TeamHead {
  return { handle: `h${sessionId}`, sessionId, agent: "codex", title: `Task ${sessionId}`, status, startedAtUnixMs: 1, live: status === "running", ...(detail ? { detail } : {}) };
}

function team(enabled: boolean, heads: TeamHead[] = [], leadUnavailable?: string): SessionTeam {
  return { leadSessionId: "lead", settings: { enabled, members: enabled ? [{ agent: "codex" }, { agent: "muse" }] : [], minutesPerHead: 30, worktrees: false }, leadRoute: "tool", heads, ...(leadUnavailable ? { leadUnavailable } : {}) };
}

function members(props: Partial<Parameters<typeof TeamMembers>[0]> = {}) {
  const handlers = { onStop: vi.fn(async () => undefined), onOpen: vi.fn() };
  const view = render(<TeamMembers agentName={agentName} connected loadDetail={vi.fn(async () => ({}))} team={team(true)} waiting={new Set()} {...handlers} {...props} />);
  return { ...view, ...handlers };
}

function setup(props: Partial<Parameters<typeof TeamSetup>[0]> = {}) {
  const onConfigure = vi.fn(async () => true);
  const onDone = vi.fn();
  const view = render(<TeamSetup agents={agents} connected leadAgent="claude" onConfigure={onConfigure} onDone={onDone} team={team(false)} {...props} />);
  return { ...view, onConfigure, onDone };
}

/** The composer's Collaborate menu, where an open conversation's team is set. */
function menu(props: Partial<Parameters<typeof CollaborateMenu>[0]> = {}) {
  const all = { agents, connected: true, prompt: "", promptBlocked: false, leadAgent: "claude" as const, team: team(false), reviewThisAvailable: false,
    conversation: { sessionId: "lead", agent: "claude" as const, workspacePath: "/w" }, onConfigureTeam: vi.fn(async () => true), onReviewThis: vi.fn(),
    onStartCompetition: vi.fn(async () => undefined), onStartReviewLoop: vi.fn(async () => undefined), ...props };
  const view = render(<CollaborateMenu {...all} />);
  return { ...view, props: all, trigger: screen.getByRole("button", { name: /Collaborate/ }) as HTMLButtonElement };
}

describe("members in the background view", () => {
  it("shows nothing until the leader has members", () => {
    members({ team: team(false) });
    expect(screen.queryByRole("region", { name: "Members" })).toBeNull();
    cleanup();
    members({ team: undefined });
    expect(screen.queryByRole("region", { name: "Members" })).toBeNull();
  });

  it("says which model and effort each member started on", () => {
    const quick = { ...head("1", "running"), model: "fast", reasoningEffort: "low" };
    const deep = { ...head("2", "running"), model: "deep", reasoningEffort: "high" };
    members({ team: team(true, [quick, deep]) });
    const rows = within(screen.getByRole("region", { name: "Members" })).getAllByRole("listitem");
    expect(within(rows[0]).getByText(/^h1 · Codex · fast · low · Running · /)).toBeTruthy();
    expect(within(rows[1]).getByText(/^h2 · Codex · deep · high · Running · /)).toBeTruthy();
  });

  it("lists members with Open and Stop, and stops all that run", async () => {
    const heads = [head("1", "running"), head("2", "completed"), head("3", "stopped", "Stopped by the leader.")];
    const { onOpen, onStop } = members({ team: team(true, heads) });
    const region = screen.getByRole("region", { name: "Members" });
    expect(within(region).getByText("1 running")).toBeTruthy();
    const rows = within(region).getAllByRole("listitem");
    expect(rows.map((row) => within(row).getAllByRole("button").map((control) => control.textContent))).toEqual([["Open", "Stop"], ["Open"], ["Open"]]);
    // Its facts, with how long it worked.
    expect(within(rows[2]).getByText(/^h3 · Codex · Stopped · \d+ ?[a-z]+.* · Stopped by the leader\.$/)).toBeTruthy();
    fireEvent.click(within(rows[1]).getByRole("button", { name: "Open" }));
    expect(onOpen).toHaveBeenCalledWith("2");
    await act(async () => { fireEvent.click(within(rows[0]).getByRole("button", { name: "Stop" })); });
    expect(onStop).toHaveBeenCalledWith("1");
    await act(async () => { fireEvent.click(within(region).getByRole("button", { name: "Stop all" })); });
    expect(onStop).toHaveBeenLastCalledWith(undefined);
  });

  it("says when every member has finished, and what a member's worktree brought back", () => {
    const merged = { ...head("1", "completed"), merged: { changed: ["a.rs", "b.rs"], conflicts: ["b.rs"] } };
    const kept = head("2", "stopped", "Stopped by the leader. Its changes were not merged; they stay in its worktree at /state/team-worktrees/x.");
    members({ team: team(true, [merged, kept]) });
    const region = screen.getByRole("region", { name: "Members" });
    expect(within(region).getByText("2 members, none running")).toBeTruthy();
    expect(within(region).queryByRole("button", { name: "Stop all" })).toBeNull();
    const rows = within(region).getAllByRole("listitem");
    expect(within(rows[0]).getByText(/merged 2 files, 1 with conflicts/)).toBeTruthy();
    expect(within(rows[1]).getByText(/they stay in its worktree at \/state\/team-worktrees\/x/)).toBeTruthy();
  });

  it("offers to merge back a worktree a finished member kept, once the user confirms", async () => {
    const worktree = "/state/team-worktrees/x";
    const kept = { ...head("1", "stopped", "Stopped by the leader."), worktree };
    const merged = { ...head("2", "completed"), merged: { changed: ["a.rs"], conflicts: [] } };
    const working = { ...head("3", "running"), worktree };
    const onMerge = vi.fn(async () => undefined);
    members({ team: team(true, [kept, merged, working]), onMerge });
    const rows = within(screen.getByRole("region", { name: "Members" })).getAllByRole("listitem");
    expect(rows.map((row) => within(row).getAllByRole("button").map((control) => control.textContent))).toEqual([["Open", "Merge back"], ["Open"], ["Open", "Stop"]]);
    const confirm = vi.spyOn(globalThis, "confirm").mockReturnValue(false);
    const mergeBack = within(rows[0]).getByRole("button", { name: "Merge back" });
    await act(async () => { fireEvent.click(mergeBack); });
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("“Task 1”"));
    expect(onMerge).not.toHaveBeenCalled();
    confirm.mockReturnValue(true);
    await act(async () => { fireEvent.click(mergeBack); });
    expect(onMerge).toHaveBeenCalledWith("1");
    confirm.mockRestore();
  });

  it("keeps a member whose merge left paths with nowhere to go, and offers to merge it again", () => {
    const worktree = "/state/team-worktrees/x";
    const partly = { ...head("1", "completed", "Its changes could not be merged back (not written to your checkout: vendor/tool); they stay in its worktree at /state/team-worktrees/x."),
      worktree, merged: { changed: [], conflicts: [], unmerged: ["vendor/tool"] } };
    members({ team: team(true, [partly]), onMerge: vi.fn(async () => undefined) });
    const row = within(screen.getByRole("region", { name: "Members" })).getAllByRole("listitem")[0];
    expect(within(row).getByText(/merged 0 files, 1 not merged · Its changes could not be merged back/)).toBeTruthy();
    expect(within(row).getByRole("button", { name: "Merge back" })).toBeTruthy();
  });

  it("offers no merge without a handler, and none while disconnected", () => {
    const kept = { ...head("1", "failed"), worktree: "/state/team-worktrees/x" };
    members({ team: team(true, [kept]) });
    expect(screen.queryByRole("button", { name: "Merge back" })).toBeNull();
    cleanup();
    members({ connected: false, team: team(true, [kept]), onMerge: vi.fn(async () => undefined) });
    expect((screen.getByRole("button", { name: "Merge back" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("puts the latest round first and folds earlier ones", () => {
    const earlier = { ...head("1", "completed"), startedAtUnixMs: 1, finishedAtUnixMs: 10 };
    const latest = { ...head("2", "running"), startedAtUnixMs: 20 };
    members({ team: team(true, [earlier, latest]) });
    const region = screen.getByRole("region", { name: "Members" });
    const lists = region.querySelectorAll(".team-member-list");
    expect(within(lists[0] as HTMLElement).getByText("Task 2")).toBeTruthy();
    expect(within(region).getByText("Earlier members (1)")).toBeTruthy();
    expect(within(lists[1] as HTMLElement).getByText("Task 1")).toBeTruthy();
  });

  it("reads a member's task and report when they are unfolded", async () => {
    const loadDetail = vi.fn(async () => ({ brief: "Look up the parser.", report: "The parser is in src/parse.rs." }));
    members({ team: team(true, [head("1", "completed")]), loadDetail });
    expect(loadDetail).not.toHaveBeenCalled();
    const row = within(screen.getByRole("region", { name: "Members" })).getAllByRole("listitem")[0];
    const [task, report] = row.querySelectorAll("details");
    await act(async () => { (task as HTMLDetailsElement).open = true; task.dispatchEvent(new Event("toggle")); });
    expect(await within(row).findByText("Look up the parser.")).toBeTruthy();
    await act(async () => { (report as HTMLDetailsElement).open = true; report.dispatchEvent(new Event("toggle")); });
    expect(within(row).getByText("The parser is in src/parse.rs.")).toBeTruthy();
    // Read once for both.
    expect(loadDetail).toHaveBeenCalledTimes(1);
    expect(loadDetail).toHaveBeenCalledWith("1");
  });

  it("says which member waits for the user", () => {
    members({ team: team(true, [head("1", "running"), head("2", "running")]), waiting: new Set(["2"]) });
    const rows = within(screen.getByRole("region", { name: "Members" })).getAllByRole("listitem");
    expect(within(rows[0]).queryByText(/Waiting for you/)).toBeNull();
    expect(within(rows[1]).getByText(/Waiting for you/)).toBeTruthy();
  });

  it("disables stopping while disconnected", () => {
    members({ connected: false, team: team(true, [head("1", "running")]) });
    expect((screen.getByRole("button", { name: "Stop" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Stop all" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("team control", () => {
  it("switches delegation on with members of its own choosing, noting Claude's restart", async () => {
    const { onConfigure, onDone } = setup();
    const save = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    fireEvent.click(screen.getByRole("switch", { name: /Let this conversation lead a team/ }));
    // On with no member is not something the service accepts.
    expect(screen.getByText("Add at least one member.")).toBeTruthy();
    expect(save.disabled).toBe(true);
    expect(screen.getByText(/restarts this conversation's process/)).toBeTruthy();
    // Two members on one Agent: the second starts on the first one's Agent.
    fireEvent.click(screen.getByRole("button", { name: "Add member" }));
    fireEvent.change(screen.getByRole("combobox", { name: "codex-1's Agent" }), { target: { value: "muse" } });
    fireEvent.click(screen.getByRole("button", { name: "Add member" }));
    expect(screen.getByRole("combobox", { name: "muse-2's Agent" })).toBeTruthy();
    fireEvent.change(screen.getByRole("combobox", { name: "Time for each part" }), { target: { value: "60" } });
    fireEvent.click(screen.getByRole("switch", { name: /Each member in its own worktree/ }));
    await act(async () => { fireEvent.click(save); });
    expect(onConfigure).toHaveBeenCalledWith({ enabled: true, members: [{ agent: "muse" }, { agent: "muse" }], minutesPerHead: 60, worktrees: true });
    expect(onDone).toHaveBeenCalled();
  });

  it("shows the team's state on the Collaborate control, and refuses where the conversation cannot lead", () => {
    const { rerender, trigger, props } = menu({ team: { ...team(true, [head("1", "running")]), settings: { enabled: true, members: [{ agent: "codex" }, { agent: "codex" }, { agent: "muse" }], minutesPerHead: 30, worktrees: true } } });
    expect(trigger.title).toBe("On · Codex ×2, Muse Code · 30 min each · own worktrees");
    fireEvent.click(trigger);
    const row = screen.getByRole("button", { name: /^Team/ }) as HTMLButtonElement;
    expect(row.textContent).toContain("On");
    expect(row.disabled).toBe(false);
    rerender(<CollaborateMenu {...props} leadAgent="codex" team={team(false, [], "This Codex conversation was started without Synchord's team tool.")} />);
    const refused = screen.getByRole("button", { name: /^Team/ }) as HTMLButtonElement;
    expect(refused.disabled).toBe(true);
    expect(refused.title).toContain("started without");
    // An Agent that cannot lead at all has the row, closed, with its reason.
    rerender(<CollaborateMenu {...props} leadAgent={undefined} team={undefined} />);
    expect((screen.getByRole("button", { name: /^Team/ }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("sets the team on the menu's Team page, as wide as the other setups", async () => {
    const { trigger, props } = menu();
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("button", { name: /^Team/ }));
    expect(document.querySelector(".collab-layer")?.className).toContain("is-setup");
    fireEvent.click(screen.getByRole("switch", { name: /Let this conversation lead a team/ }));
    fireEvent.click(screen.getByRole("button", { name: "Add member" }));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Save" })); });
    expect(props.onConfigureTeam).toHaveBeenCalledWith({ enabled: true, members: [{ agent: "codex" }], minutesPerHead: 30, worktrees: false });
    // Saved, the menu closes.
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
  });

  it("says why a lead that is on cannot delegate now", () => {
    setup({ team: team(true, [], "Claude Code loads Synchord's team tool when its process starts; reopen this conversation to lead.") });
    expect(screen.getByRole("status").textContent).toContain("reopen this conversation");
    expect(screen.getByText(/No members yet/)).toBeTruthy();
  });

  it("says the reason in the reader's language", () => {
    render(<LocaleProvider locale="zh-Hans"><TeamSetup agents={agents} connected leadAgent="grok" onConfigure={vi.fn(async () => true)} onDone={vi.fn()}
      team={team(true, [], "Grok Build loads Synchord's team tool when the conversation opens. Reopen this conversation to lead.")} /></LocaleProvider>);
    expect(screen.getByRole("status").textContent).toBe("Grok Build 在打开对话时加载 Synchord 的团队工具。重新打开这个对话才能带队。");
  });

  it("says Grok Build reloads the conversation and Muse Code restarts its host, either way", () => {
    setup({ leadAgent: "grok" });
    expect(screen.queryByText(/reloads this conversation/)).toBeNull();
    fireEvent.click(screen.getByRole("switch", { name: /Let this conversation lead a team/ }));
    expect(screen.getByText("Grok Build reloads this conversation to load the team tool.")).toBeTruthy();
    cleanup();
    setup({ leadAgent: "muse", team: team(true) });
    expect(screen.queryByText(/restarts this conversation's host/)).toBeNull();
    fireEvent.click(screen.getByRole("switch", { name: /Let this conversation lead a team/ }));
    expect(screen.getByText("Muse Code restarts this conversation's host and resumes it without the team tool.")).toBeTruthy();
    cleanup();
    // Antigravity leads through its conversation's MCP too, reloading it.
    setup({ leadAgent: "antigravity", team: { ...team(false), leadRoute: "tool" } });
    fireEvent.click(screen.getByRole("switch", { name: /Let this conversation lead a team/ }));
    expect(screen.getByText("Antigravity reloads this conversation to load the team tool.")).toBeTruthy();
    cleanup();
    // A service before the team tool reached them: the lead delegates in its replies, nothing reloads.
    setup({ leadAgent: "muse", team: { ...team(false), leadRoute: "block" } });
    fireEvent.click(screen.getByRole("switch", { name: /Let this conversation lead a team/ }));
    expect(screen.queryByText(/restarts this conversation's host/)).toBeNull();
  });

  it("tells the user of a lead without the team tool how it delegates", () => {
    setup({ leadAgent: "grok", team: { ...team(false), leadRoute: "block" } });
    expect(screen.queryByText(/delegates in its replies/)).toBeNull();
    fireEvent.click(screen.getByRole("switch", { name: /Let this conversation lead a team/ }));
    expect(screen.getByText(/delegates in its replies/)).toBeTruthy();
    cleanup();
    setup({ team: team(true) });
    expect(screen.queryByText(/delegates in its replies/)).toBeNull();
  });

  it("sets each member's model and effort on its own, from its Agent's catalog", () => {
    const onChange = vi.fn();
    const choices = [{ id: "codex" as const, name: "Codex", models: [{ id: "gpt-a", name: "GPT A" }, { id: "gpt-b", name: "GPT B" }], efforts: (model: string) => model === "gpt-b" ? ["low", "high"] : ["low"] }];
    const settings = { ...DEFAULT_TEAM, enabled: true, members: [{ agent: "codex" as const, model: "gpt-b" }, { agent: "codex" as const, model: "gpt-a" }] };
    render(<div className="collab-form"><TeamSettingsEditor agents={choices} disabled={false} onChange={onChange} settings={settings} /></div>);
    const popover = screen.getByRole("group");
    // Two members of one Agent, each with its own choice.
    fireEvent.change(within(popover).getByRole("combobox", { name: "codex-1's effort" }), { target: { value: "high" } });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ members: [{ agent: "codex", model: "gpt-b", reasoningEffort: "high" }, { agent: "codex", model: "gpt-a" }] }));
    // A new model starts on its own default effort; the default model is no entry.
    fireEvent.change(within(popover).getByRole("combobox", { name: "codex-2's model" }), { target: { value: "gpt-b" } });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ members: [{ agent: "codex", model: "gpt-b" }, { agent: "codex", model: "gpt-b" }] }));
    fireEvent.change(within(popover).getByRole("combobox", { name: "codex-1's model" }), { target: { value: "" } });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ members: [{ agent: "codex" }, { agent: "codex", model: "gpt-a" }] }));
    fireEvent.click(within(popover).getByRole("button", { name: "Remove codex-2" }));
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ members: [{ agent: "codex", model: "gpt-b" }] }));
  });

  it("sets each member's permission mode from its Agent's modes, the default named", () => {
    const onChange = vi.fn();
    const modes = [{ value: "agent-full-access", name: "Full access", description: "Unrestricted" }, { value: "read-only", name: "Ask for approval", description: "Always ask" }];
    const choices = [{ id: "codex" as const, name: "Codex", permissionModes: modes }, { id: "muse" as const, name: "Muse Code" }];
    const settings = { ...DEFAULT_TEAM, enabled: true, members: [{ agent: "codex" as const }, { agent: "codex" as const, permissionMode: "read-only" }, { agent: "muse" as const }] };
    render(<div className="collab-form"><TeamSettingsEditor agents={choices} disabled={false} onChange={onChange} settings={settings} /></div>);
    const popover = screen.getByRole("group");
    const first = within(popover).getByRole("combobox", { name: "codex-1's permission mode" }) as HTMLSelectElement;
    expect([...first.options].map((option) => option.textContent)).toEqual(["Default (Full access)", "Full access", "Ask for approval"]);
    expect((within(popover).getByRole("combobox", { name: "codex-2's permission mode" }) as HTMLSelectElement).value).toBe("read-only");
    // An Agent that reports no modes offers no choice.
    expect(within(popover).queryByRole("combobox", { name: "muse-1's permission mode" })).toBeNull();
    fireEvent.change(first, { target: { value: "read-only" } });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ members: [{ agent: "codex", permissionMode: "read-only" }, { agent: "codex", permissionMode: "read-only" }, { agent: "muse" }] }));
    fireEvent.change(within(popover).getByRole("combobox", { name: "codex-2's permission mode" }), { target: { value: "" } });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ members: [{ agent: "codex" }, { agent: "codex" }, { agent: "muse" }] }));
  });

  it("says which permission mode each member started in", () => {
    const asking = { ...head("1", "running"), permissionMode: "read-only" };
    members({ team: team(true, [asking]), modeName: (_agent, mode) => mode === "read-only" ? "Ask for approval" : mode });
    const row = within(screen.getByRole("region", { name: "Members" })).getAllByRole("listitem")[0];
    expect(within(row).getByText(/^h1 · Codex · Ask for approval · Running · /)).toBeTruthy();
  });

  it("keeps every head the lead started reachable from the team's page", () => {
    const onOpenHead = vi.fn();
    const heads = [head("1", "completed"), head("2", "stopped")];
    const { onDone } = setup({ team: team(false, heads), onOpenHead });
    fireEvent.click(screen.getByText("Members so far (2)"));
    fireEvent.click(screen.getByRole("button", { name: /Task 1/ }));
    expect(onOpenHead).toHaveBeenCalledWith("1");
    expect(onDone).toHaveBeenCalled();
  });

  it("chooses a new conversation's team on the start page's Collaborate menu, as it changes", () => {
    const onChange = vi.fn();
    const { trigger } = menu({ conversation: { sessionId: null, agent: "codex", workspacePath: "/w" }, leadAgent: "codex", team: undefined,
      newTeam: { settings: DEFAULT_TEAM, onChange, note: "Codex note" } });
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("button", { name: /^Team/ }));
    const page = screen.getByRole("dialog", { name: "Collaborate" });
    expect(within(page).getByText("Codex note")).toBeTruthy();
    fireEvent.click(within(page).getByRole("switch", { name: /Let this conversation lead a team/ }));
    expect(onChange).toHaveBeenCalledWith({ ...DEFAULT_TEAM, enabled: true });
    // Nothing to save: Done closes it, the choice already made.
    fireEvent.click(within(page).getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
  });
});
