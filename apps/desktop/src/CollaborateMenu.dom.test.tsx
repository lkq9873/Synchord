// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { COLLABORATION_CHOICES_KEY, CollaborateMenu } from "./CollaborateMenu";
import type { AgentKind } from "./generated/AgentKind";

beforeEach(() => { localStorage.clear(); });
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const models = (...ids: string[]) => ids.map((id) => ({ id, name: id.toUpperCase() }));
const agents = [
  { id: "claude" as const, name: "Claude Code", models: models("opus", "haiku"), efforts: () => ["low", "high"], permissionModes: [{ value: "default", name: "Ask" }, { value: "auto", name: "Auto" }] },
  { id: "codex" as const, name: "Codex", models: models("gpt-a"), efforts: () => ["low"], permissionModes: [{ value: "read-only", name: "Read only" }] },
  { id: "grok" as const, name: "Grok Build", models: models("grok-4.5") },
];
const capabilities = { readOnlyAgents: ["codex", "claude"] as AgentKind[], minCompetitionMembers: 2, maxCompetitionMembers: 3, maxCheckTimeoutSeconds: 1800, maxReviewRounds: 4,
  minDiscussionMembers: 2, maxDiscussionMembers: 3, maxListLimit: 100, maxListPageBytes: 8_388_608 };

function menu(props: Partial<Parameters<typeof CollaborateMenu>[0]> = {}, trigger: string | RegExp = /^Collaborate/) {
  const all = { agents, capabilities, connected: true, prompt: "Add a rate limit", promptBlocked: false, leadAgent: "claude" as const, reviewThisAvailable: true,
    conversation: { sessionId: "s1", agent: "claude" as const, workspacePath: "/w", model: "haiku", reasoningEffort: "high" },
    onConfigureTeam: vi.fn(async () => true), onReviewThis: vi.fn(), onStartCompetition: vi.fn(async () => undefined), onStartReviewLoop: vi.fn(async () => undefined), ...props };
  const view = render(<CollaborateMenu {...all} />);
  fireEvent.click(screen.getByRole("button", { name: trigger }));
  return { ...view, props: all };
}
const way = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name}`) });
const chip = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;

describe("the Collaborate menu", () => {
  it("offers a team, a review and a competition, each with a picture of what it does", () => {
    menu();
    expect(screen.getAllByRole("button").filter((button) => button.classList.contains("collab-way")).map((button) => button.querySelector("strong")?.textContent)).toEqual(["Team", "Review", "Competition"]);
    fireEvent.mouseEnter(way("Competition"));
    expect(screen.getByText("Competition: several Agents each write a version")).toBeTruthy();
    expect(screen.getByText(/The text in the composer goes to the 2–3 Agents you choose/)).toBeTruthy();
    fireEvent.mouseEnter(way("Review"));
    expect(screen.getByText("Review: another Agent checks the work")).toBeTruthy();
  });

  it("offers taking turns and asking several with the conversations one has, below the three, each with its picture", () => {
    const turns = vi.fn();
    const several = vi.fn();
    menu({ sequential: { available: true, active: false, open: turns }, fanout: { available: false, open: several } });
    const rows = screen.getAllByRole("button").filter((button) => button.classList.contains("collab-way"));
    expect(rows.map((row) => row.querySelector("strong")?.textContent)).toEqual(["Team", "Review", "Competition", "Take turns", "Ask several"]);
    expect(screen.getByText("With existing conversations")).toBeTruthy();
    fireEvent.mouseEnter(rows[3]);
    expect(screen.getByText("Take turns: your conversations pass the work along")).toBeTruthy();
    // Not offered while it cannot be, and says why.
    expect((rows[4] as HTMLButtonElement).disabled).toBe(true);
    expect(rows[4].title).toMatch(/two idle conversations in different folders/);
    fireEvent.click(rows[3]);
    expect(turns).toHaveBeenCalled();
    expect(several).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
  });

  it("continues a turn-taking run under way: named on the control, first in the menu", () => {
    const open = vi.fn();
    menu({ sequential: { available: true, active: true, open } }, "Continue taking turns");
    const rows = screen.getAllByRole("button").filter((button) => button.classList.contains("collab-way"));
    expect(rows.map((row) => row.querySelector("strong")?.textContent)).toEqual(["Continue taking turns", "Team", "Review", "Competition"]);
    fireEvent.click(rows[0]);
    expect(open).toHaveBeenCalled();
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
  });

  it("starts a competition on the composer's words, with the chosen members and a judge that only reads", async () => {
    const { props } = menu();
    fireEvent.click(way("Competition"));
    // This conversation's Agent and the next, on this conversation's model and effort where it is the same Agent.
    expect(chip("Claude Code").getAttribute("aria-pressed")).toBe("true");
    expect(chip("Codex").getAttribute("aria-pressed")).toBe("true");
    expect(chip("Grok Build").getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(chip("Grok Build"));
    fireEvent.click(chip("Codex"));
    fireEvent.change(screen.getByRole("textbox", { name: /Check command/ }), { target: { value: "  npm test  " } });
    // Only an Agent held to reading judges, and it takes no approval mode.
    const judge = screen.getByRole("combobox", { name: "Judge, reading only" }) as HTMLSelectElement;
    expect([...judge.options].map((option) => option.textContent)).toEqual(["No judge: rank by the checks", "Claude Code", "Codex"]);
    expect(screen.getAllByRole("combobox", { name: "How Claude Code's tool calls are approved" })).toHaveLength(1);
    expect(screen.getByText("Only Claude Code, Codex can be held to reading, so only they judge or review.")).toBeTruthy();
    // What it takes, said before it starts.
    expect(screen.getByText(/Starts 2 new conversations at once, each on its own Agent's allowance, and the judge once after\./)).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Start · 2 Agents" })); });
    expect(props.onStartCompetition).toHaveBeenCalledWith({
      workspacePath: "/w", originSessionId: "s1", task: "Add a rate limit",
      members: [{ agent: "claude", model: "haiku", reasoningEffort: "high", permissionMode: null }, { agent: "grok", model: "grok-4.5", reasoningEffort: null, permissionMode: null }],
      checkCommand: { command: "npm test", timeoutSeconds: 600 },
      judge: { agent: "claude", model: "haiku", reasoningEffort: "high", permissionMode: null },
    });
    // Started, the menu closes, and the next one starts on these choices.
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
    expect(JSON.parse(localStorage.getItem(COLLABORATION_CHOICES_KEY)!)).toMatchObject({ members: ["claude", "grok"], judge: "claude", checkCommand: "npm test", checkMinutes: 10 });
    fireEvent.click(screen.getByRole("button", { name: /^Collaborate/ }));
    fireEvent.click(way("Competition"));
    expect(chip("Grok Build").getAttribute("aria-pressed")).toBe("true");
    expect(chip("Codex").getAttribute("aria-pressed")).toBe("false");
  });

  it("holds a discussion among the members chosen, on the composer's words, where the service can", async () => {
    const onStartDiscussion = vi.fn(async () => undefined);
    menu({ onStartDiscussion });
    const rows = screen.getAllByRole("button").filter((button) => button.classList.contains("collab-way"));
    expect(rows.map((row) => row.querySelector("strong")?.textContent)).toEqual(["Team", "Review", "Competition", "Discussion"]);
    fireEvent.mouseEnter(way("Discussion"));
    expect(screen.getByText("Discussion: Agents speak in turn, you choose who")).toBeTruthy();
    fireEvent.click(way("Discussion"));
    expect(chip("Claude Code").getAttribute("aria-pressed")).toBe("true");
    expect(chip("Codex").getAttribute("aria-pressed")).toBe("true");
    // A discussion has no check and no judge.
    expect(screen.queryByRole("combobox", { name: "Judge, reading only" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: /Check command/ })).toBeNull();
    expect(screen.getByText(/Prepares 2 worktrees; each time you choose an Agent, it answers once on its own allowance\./)).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Start the discussion · 2 Agents" })); });
    expect(onStartDiscussion).toHaveBeenCalledWith({ workspacePath: "/w", originSessionId: "s1", task: "Add a rate limit",
      members: [{ agent: "claude", model: "haiku", reasoningEffort: "high", permissionMode: null }, { agent: "codex", model: "gpt-a", reasoningEffort: null, permissionMode: null }] });
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
    expect(JSON.parse(localStorage.getItem(COLLABORATION_CHOICES_KEY)!)).toMatchObject({ discussionMembers: ["claude", "codex"] });
  });

  it("refuses a task the composer cannot give, and says why", () => {
    menu({ prompt: "" });
    fireEvent.click(way("Competition"));
    expect(screen.getByText("Write the task in the composer first.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Start · 2 Agents" }) as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    menu({ prompt: "/review the diff" });
    fireEvent.click(way("Competition"));
    expect(screen.getByText(/a leading \/ or ! would run as a command/)).toBeTruthy();
    cleanup();
    menu({ promptBlocked: true });
    fireEvent.click(way("Competition"));
    expect(screen.getByText(/take off the attachment or the skill first/)).toBeTruthy();
  });

  // A setup is not lost to writing its task, and what cannot be used says why where it is.
  it("keeps a run's setup while its task is written in the composer, and closes it elsewhere", () => {
    const view = (prompt: string) => <div className="composer">
      <div className="composer-box"><textarea aria-label="Task" defaultValue={prompt} /></div>
      <CollaborateMenu agents={agents} capabilities={capabilities} connected conversation={{ sessionId: "s1", agent: "claude", workspacePath: "/w" }} leadAgent="claude"
        onConfigureTeam={vi.fn(async () => true)} onReviewThis={vi.fn()} onStartCompetition={vi.fn(async () => undefined)} onStartReviewLoop={vi.fn(async () => undefined)}
        prompt={prompt} promptBlocked={false} reviewThisAvailable />
      <button type="button">Elsewhere</button>
    </div>;
    const { rerender } = render(view(""));
    fireEvent.click(screen.getByRole("button", { name: /^Collaborate/ }));
    fireEvent.click(way("Competition"));
    fireEvent.click(chip("Grok Build"));
    expect(screen.getByText("Write the task in the composer first.")).toBeTruthy();
    const task = screen.getByRole("textbox", { name: "Task" });
    fireEvent.pointerDown(task);
    act(() => { task.focus(); });
    rerender(view("Add a rate limit"));
    // The same setup, its members as they were chosen, ready to start on the words written.
    expect(chip("Grok Build").getAttribute("aria-pressed")).toBe("true");
    expect((screen.getByRole("button", { name: "Start · 3 Agents" }) as HTMLButtonElement).disabled).toBe(false);
    fireEvent.pointerDown(screen.getByRole("button", { name: "Elsewhere" }));
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
  });

  it("says in the row why a way cannot be used, and that a project is needed without one", () => {
    menu({ projectless: true, leadAgent: undefined, onStartDiscussion: vi.fn(async () => undefined), fanout: { available: false, open: vi.fn() } });
    const rows = screen.getAllByRole("button").filter((button) => button.classList.contains("collab-way")) as HTMLButtonElement[];
    const reasons = Object.fromEntries(rows.map((row) => [row.querySelector("strong")?.textContent, row.disabled ? row.querySelector(".collab-way-reason")?.textContent : undefined]));
    expect(reasons).toEqual({
      Team: "Works in a project's folder: choose a project above.",
      Review: "Works in a project's folder: choose a project above.",
      Competition: "Works in a project's folder: choose a project above.",
      Discussion: "Works in a project's folder: choose a project above.",
      "Ask several": "Needs words in the composer without attachments, and two idle conversations in different folders.",
    });
    cleanup();
    // In a project, an Agent that cannot lead says that, not the project.
    menu({ leadAgent: undefined });
    expect(way("Team").querySelector(".collab-way-reason")?.textContent).toBe("This conversation's Agent cannot lead a team");
    expect((way("Review") as HTMLButtonElement).disabled).toBe(false);
  });

  it("sends this conversation's changes to a reviewer the way the Review view does", () => {
    const { props } = menu();
    fireEvent.click(way("Review"));
    fireEvent.click(screen.getByRole("radio", { name: /This conversation's changes/ }));
    fireEvent.click(screen.getByRole("button", { name: "Choose a reviewer…" }));
    expect(props.onReviewThis).toHaveBeenCalled();
    expect(screen.queryByRole("dialog", { name: "Collaborate" })).toBeNull();
    cleanup();
    // Not while this conversation's turn is at work.
    menu({ reviewThisAvailable: false, prompt: "" });
    fireEvent.click(way("Review"));
    expect(screen.getByText("Wait until this conversation's turn ends.")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Choose a reviewer…" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("hands the composer's task to an implementer and a reviewer, for rounds up to a limit", async () => {
    const { props } = menu();
    fireEvent.click(way("Review"));
    // With words in the composer, the task in rounds is the one chosen.
    expect((screen.getByRole("radio", { name: /The task in the composer/ }) as HTMLInputElement).checked).toBe(true);
    const rounds = screen.getByRole("combobox", { name: "Rounds at most" }) as HTMLSelectElement;
    expect([...rounds.options].map((option) => option.value)).toEqual(["1", "2", "3", "4"]);
    expect(rounds.value).toBe("2");
    fireEvent.change(rounds, { target: { value: "3" } });
    fireEvent.change(screen.getByRole("textbox", { name: /Check command/ }), { target: { value: "cargo test" } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Start" })); });
    expect(props.onStartReviewLoop).toHaveBeenCalledWith({
      workspacePath: "/w", originSessionId: "s1", task: "Add a rate limit",
      implementer: { agent: "claude", model: "haiku", reasoningEffort: "high", permissionMode: null },
      // Another Agent reviews, held to reading.
      reviewer: { agent: "codex", model: "gpt-a", reasoningEffort: null, permissionMode: null },
      maxRounds: 3, checkCommand: { command: "cargo test", timeoutSeconds: 600 },
    });
  });

  it("starts from the start page, with no conversation yet: the composer's task in rounds, and no origin", async () => {
    const { props } = menu({ conversation: { sessionId: null, agent: "claude", workspacePath: "/w", model: "haiku" }, reviewThisAvailable: false });
    fireEvent.click(way("Review"));
    // No conversation, no changes of its own to review.
    expect(screen.queryByRole("radio")).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Start" })); });
    expect(props.onStartReviewLoop).toHaveBeenCalledWith(expect.objectContaining({ workspacePath: "/w", originSessionId: null, task: "Add a rate limit" }));
  });

  it("says why a start did not go through, and stays open", async () => {
    const { props } = menu({ onStartCompetition: vi.fn(async () => { throw new Error("remote RPC error -32602: The check command is too long."); }) });
    fireEvent.click(way("Competition"));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Start · 2 Agents" })); });
    expect(props.onStartCompetition).toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toBe("Could not start: The check command is too long.");
    expect(screen.getByRole("dialog", { name: "Collaborate" })).toBeTruthy();
  });
});
