// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HistoryDialog } from "./HistoryDialog";
import { LocaleProvider } from "./locale";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { NativeSessionSummary } from "./generated/NativeSessionSummary";
import { agentWorkspacePath, callAgentd, pickWorkspacePath } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), agentWorkspacePath: vi.fn(), pickWorkspacePath: vi.fn() }));
beforeEach(() => { vi.resetAllMocks(); });
afterEach(cleanup);

// One place for history -- Synchord's own conversations
// with the archived ones, and each Agent's own beside them.
const agent = (id: AgentDescriptor["id"], name: string): AgentDescriptor => ({ id, name, available: true, capabilities: [], models: [], reasoningEfforts: [] });
const codex = agent("codex", "Codex"), claude = agent("claude", "Claude Code"), muse = agent("muse", "Muse Code");
const saved = (sessionId: string, more: Partial<DurableSession>): DurableSession => ({ sessionId, workspaceRoot: "root", workspacePath: "/projects/shop", agent: "codex", agentVersion: "fixture", transport: "native",
  title: sessionId, favorite: false, archived: false, createdAtUnixMs: 1_790_000_000_000, updatedAtUnixMs: 1_790_000_000_000, ...more });
const pagination = saved("a", { title: "Order pagination", updatedAtUnixMs: 1_790_000_300_000 });
const forms = saved("b", { title: "Login form checks", agent: "claude", workspacePath: "/projects/web", archived: true, updatedAtUnixMs: 1_790_000_200_000 });
const summary: NativeSessionSummary = { identity: { agent: "muse", transport: "msp", nativeSessionId: "native-id" }, title: "CLI conversation", workspacePath: "/original", busy: false };
const events = (turns: number) => Array.from({ length: turns }, (_, index) => [
  { sessionId: "a", seq: index * 2 + 1, turnId: `turn-${index}`, event: { type: "turn_started", prompt: `Question ${index + 1}`, attachments: [] } },
  { sessionId: "a", seq: index * 2 + 2, turnId: `turn-${index}`, event: { type: "agent_message_chunk", text: `Answer ${index + 1}` } },
]).flat();
const sources = () => within(screen.getByRole("navigation", { name: "Where from" }));
const list = () => within(document.querySelector(".native-history-list") as HTMLElement);

function view(sessions: DurableSession[], props: Partial<Parameters<typeof HistoryDialog>[0]> = {}) {
  return <HistoryDialog sessions={sessions} allAgents={[codex, claude, muse]} agents={[muse]} pages={{ muse: { sessions: [summary], loading: false, nextCursor: "more" } }} connected
    onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} {...props} />;
}

it("lists Synchord's conversations, the archived ones apart, and each Agent's own beside them", () => {
  render(view([pagination, forms]));
  // The sources, with how many each holds; an Agent's is what was read so far.
  expect(sources().getByRole("button", { name: "All 2" }).getAttribute("aria-pressed")).toBe("true");
  expect(sources().getByRole("button", { name: "Archived 1" })).toBeTruthy();
  expect(sources().getByRole("button", { name: "Muse Code 1+" })).toBeTruthy();
  // Newest first, each with its Agent, its folder and what state it is in.
  const rows = list().getAllByRole("button");
  expect(rows.map((row) => row.textContent)).toEqual([expect.stringContaining("Order pagination"), expect.stringContaining("Login form checks")]);
  expect(rows[0].textContent).toContain("shop");
  expect(rows[1].textContent).toContain("Archived");
  fireEvent.change(screen.getByRole("textbox", { name: "Search conversations" }), { target: { value: "claude" } });
  expect(list().getAllByRole("button")).toHaveLength(1);
  fireEvent.click(sources().getByRole("button", { name: "Archived 1" }));
  expect(list().getAllByRole("button").map((row) => row.textContent)).toEqual([expect.stringContaining("Login form checks")]);
  // An Agent's own history is the same window's other source.
  fireEvent.click(sources().getByRole("button", { name: "Muse Code 1+" }));
  expect(list().getByRole("button", { name: /CLI conversation/ })).toBeTruthy();
  expect(screen.queryByText("Order pagination")).toBeNull();
});

it("reads a saved conversation from its record, without starting it, and opens it when asked", async () => {
  const onOpenSaved = vi.fn().mockResolvedValue(true), onClose = vi.fn();
  vi.mocked(callAgentd).mockResolvedValue({ events: events(1), hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false });
  render(view([pagination, forms], { onOpenSaved, onClose }));
  expect(screen.getByText("Select a conversation to read it.")).toBeTruthy();
  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  await screen.findByText("Answer 1");
  expect(callAgentd).toHaveBeenCalledWith("session.events", { sessionId: "a", afterSeq: 0, latestTurns: 30 });
  expect(vi.mocked(callAgentd).mock.calls.every(([method]) => method === "session.events")).toBe(true);
  expect(onOpenSaved).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Open" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(onOpenSaved).toHaveBeenCalledWith(pagination);
});

// The service reads only the newest turns of a long record (Codex's indexed
// windows) and says how many it left out.
it("asks the service for the newest turns only, and says how many it left out", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ events: events(30), hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false, earlierTurnsOmitted: 70 });
  render(view([pagination]));
  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  await screen.findByText("Answer 30");
  expect(callAgentd).toHaveBeenCalledWith("session.events", { sessionId: "a", afterSeq: 0, latestTurns: 30 });
  expect(screen.getByText("70 earlier turns not shown; open the conversation for all of it.")).toBeTruthy();
  expect(screen.getByText("Answer 1")).toBeTruthy();
});

// A service that answers with the whole record is cut here.
it("shows the newest turns of a long conversation and says how many came before", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ events: events(34), hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false });
  render(view([pagination]));
  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  await screen.findByText("Answer 34");
  expect(screen.getByText("4 earlier turns not shown; open the conversation for all of it.")).toBeTruthy();
  expect(screen.queryByText("Answer 4")).toBeNull();
  expect(screen.getByText("Answer 5")).toBeTruthy();
});

it("archives a conversation and brings an archived one back", async () => {
  const onArchiveSaved = vi.fn().mockResolvedValue(undefined);
  vi.mocked(callAgentd).mockResolvedValue({ events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false });
  const { rerender } = render(view([pagination, forms], { onArchiveSaved }));
  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Archive" }));
  await waitFor(() => expect(onArchiveSaved).toHaveBeenCalledWith(pagination, true));
  // The window is not left while that is under way.
  await waitFor(() => expect((sources().getByRole("button", { name: "Archived 1" }) as HTMLButtonElement).disabled).toBe(false));
  fireEvent.click(sources().getByRole("button", { name: "Archived 1" }));
  expect(sources().getByRole("button", { name: "Archived 1" }).getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(list().getByRole("button", { name: /Login form checks/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Unarchive" }));
  await waitFor(() => expect(onArchiveSaved).toHaveBeenCalledWith(forms, false));
  await waitFor(() => expect((screen.getByRole("button", { name: "Close" }) as HTMLButtonElement).disabled).toBe(false));
  // Brought back, it is no longer among the archived, nor shown as chosen there.
  rerender(view([pagination, { ...forms, archived: false }], { onArchiveSaved }));
  expect(sources().getByRole("button", { name: "Archived 0" })).toBeTruthy();
  expect(screen.getByText("No matching conversations.")).toBeTruthy();
  expect(screen.getByText("Select a conversation to read it.")).toBeTruthy();
});

it("deletes a conversation from Synchord only after a second ask, and says when it could not", async () => {
  const onDeleteSaved = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  vi.mocked(callAgentd).mockResolvedValue({ events: events(1), hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false });
  const imported = { ...pagination, nativeOrigin: { agent: "codex" as const, transport: "native" as const, nativeSessionId: "thread-1" } };
  const { rerender } = render(view([imported, forms], { onDeleteSaved, openState: () => "working" }));
  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  await screen.findByText("Answer 1");
  fireEvent.click(screen.getByRole("button", { name: "Delete from Synchord" }));
  const ask = screen.getByRole("alertdialog", { name: "Delete from Synchord" });
  expect(ask.textContent).toContain("This permanently removes Synchord history for “Order pagination”.");
  // One that came from its Agent's own history stays there, and one at work is stopped by it.
  expect(ask.textContent).toContain("Its native CLI conversation remains available in CLI history.");
  expect(within(ask).getByRole("alert").textContent).toBe("It is working right now; deleting it stops that work.");
  expect(onDeleteSaved).not.toHaveBeenCalled();
  fireEvent.click(within(ask).getByRole("button", { name: "Delete permanently" }));
  expect(await screen.findByText("Could not delete this conversation.")).toBeTruthy();
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(onDeleteSaved).toHaveBeenCalledTimes(2));
  expect(onDeleteSaved).toHaveBeenLastCalledWith("a");
  rerender(view([forms], { onDeleteSaved }));
  expect(screen.queryByRole("alertdialog")).toBeNull();
  expect(sources().getByRole("button", { name: "All 1" })).toBeTruthy();
});

it("is not closed or switched away from while a conversation is being opened", async () => {
  let opened!: (value: unknown) => void;
  const onOpenSaved = vi.fn(() => new Promise((resolve) => { opened = resolve; })), onClose = vi.fn();
  vi.mocked(callAgentd).mockResolvedValue({ events: [], hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false });
  render(view([pagination], { onOpenSaved, onClose }));
  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  await waitFor(() => expect((screen.getByRole("button", { name: "Close" }) as HTMLButtonElement).disabled).toBe(true));
  expect((sources().getByRole("button", { name: "Muse Code 1+" }) as HTMLButtonElement).disabled).toBe(true);
  opened(true);
  await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
});

// Antigravity's own history is two kinds, its CLI's and
// its server's, and both are to be continued or deleted from here. The
// service says what each store offers; the window lists them under the Agent.
const antigravity = agent("antigravity", "Antigravity");
const stores = [
  { id: "cli", name: "Antigravity CLI", resume: false, copyToContinue: true, importReadOnly: true, deletionUnavailableReason: "No safe connection to its writer" },
  { id: "server", name: "Antigravity server", resume: true, copyToContinue: false, importReadOnly: false,
    deletion: { operation: "delete" as const, reversible: false, requiresNativeClientsClosed: false, requiresClosedHere: true, description: "Delete this server conversation" } },
  { id: "desktop", name: "Antigravity desktop", resume: false, copyToContinue: true, importReadOnly: true },
];
const agyOffer = { agent: "antigravity" as const, search: true, preview: true, resume: false, importReadOnly: true, copyToContinue: true, sources: stores };
const row = (id: string, title: string, sourceId: string): NativeSessionSummary => ({ identity: { agent: "antigravity", transport: sourceId === "server" ? "antigravity_server" : "native", nativeSessionId: id },
  title, workspacePath: "/agy", busy: false, sourceId, sourceName: `Antigravity ${sourceId}` });
const fromCli = row("c1", "From the CLI", "cli"), onServer = row("s1", "On the server", "server");

it("lists an Agent's history as WSL's and This computer's lists, each row with what its own store offers", async () => {
  const onLoad = vi.fn().mockResolvedValue(undefined);
  vi.mocked(callAgentd).mockImplementation(async (method: string, params?: unknown) => method === "nativeHistory.read"
    ? { session: (params as { identity: { nativeSessionId: string } }).identity.nativeSessionId === "s1" ? onServer : fromCli, events: events(1), historyComplete: true, notes: [], truncated: true } : {});
  render(<HistoryDialog agents={[antigravity]} offers={[agyOffer]} connected onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()} initialSource={{ kind: "agent", agent: "antigravity" }}
    pages={{ "antigravity/cli": { sessions: [fromCli], loading: false }, "antigravity/server": { sessions: [onServer], loading: false }, "antigravity/desktop": { sessions: [], loading: false } }} />);
  const group = within(screen.getByRole("group", { name: "Antigravity" }));
  // Its two lists open under it, on the first with anything in it; an empty one is listed too.
  expect(group.getAllByRole("button").map((button) => button.textContent)).toEqual(["Antigravity 2", "WSL 2", "This computer 0"]);
  expect(group.getByRole("button", { name: "WSL 2" }).getAttribute("aria-pressed")).toBe("true");
  // One side's stores are one list, each row saying which it is from, under a line saying where they come from.
  expect(screen.getByText("From the CLI and Synchord")).toBeTruthy();
  expect(list().getByRole("button", { name: /From the CLI/ }).textContent).toContain("CLI · /agy");
  expect(list().getByRole("button", { name: /On the server/ }).textContent).toContain("Synchord · /agy");
  fireEvent.click(list().getByRole("button", { name: /From the CLI/ }));
  await screen.findByText("Answer 1");
  expect(screen.getByRole("button", { name: "Continue as a copy" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
  // The CLI's cannot be deleted: its button is greyed and says why.
  fireEvent.click(screen.getByRole("button", { name: "Cannot delete from Antigravity's own history" }));
  expect(screen.getByRole("status").textContent).toContain("No safe connection to its writer");
  // The server's own are continued in place, and deleted.
  fireEvent.click(list().getByRole("button", { name: /On the server/ }));
  await screen.findByText("Answer 1");
  expect(screen.getByRole("button", { name: "Continue" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Continue as a copy" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Delete from Antigravity's own history" }));
  expect(screen.getByRole("alertdialog").textContent).toContain("Delete this server conversation");
  // The list is read again store by store.
  fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
  expect(onLoad).toHaveBeenCalledWith("antigravity", undefined, undefined, "cli");
  expect(onLoad).toHaveBeenLastCalledWith("antigravity", undefined, undefined, "server");
  // Windows' list is the desktop app's.
  fireEvent.click(group.getByRole("button", { name: "This computer 0" }));
  expect(screen.getByText("From the desktop app, the CLI and Synchord")).toBeTruthy();
});

// Antigravity's desktop, connected to WSL, keeps its conversations in WSL's
// own store, and Codex's desktop app a WSL project's in WSL's own catalog: WSL's list says it holds a desktop app's, and its rows say so.
it("says when a WSL list holds a desktop app's conversations, row by row", () => {
  const connected = { id: "remote", name: "Antigravity desktop, connected here", resume: false, copyToContinue: true, importReadOnly: true };
  const fromConnected = row("r1", "From the connected desktop", "remote");
  render(<HistoryDialog agents={[antigravity]} offers={[{ ...agyOffer, sources: [...stores, connected] }]} connected onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} initialSource={{ kind: "agent", agent: "antigravity" }}
    pages={{ "antigravity/cli": { sessions: [fromCli], loading: false }, "antigravity/server": { sessions: [onServer], loading: false }, "antigravity/desktop": { sessions: [], loading: false }, "antigravity/remote": { sessions: [fromConnected], loading: false } }} />);
  expect(within(screen.getByRole("group", { name: "Antigravity" })).getByRole("button", { name: "WSL 3" }).getAttribute("aria-pressed")).toBe("true");
  expect(screen.getByText("From the desktop app, the CLI and Synchord")).toBeTruthy();
  expect(list().getByRole("button", { name: /From the connected desktop/ }).textContent).toContain("Desktop app · /agy");
  cleanup();
  const fromApp: NativeSessionSummary = { identity: { agent: "codex", transport: "native", nativeSessionId: "t-1" }, title: "Asked in the app", workspacePath: "/home/me/t", busy: false, sourceId: "app", sourceName: "Codex desktop" };
  const fromTerminal: NativeSessionSummary = { identity: { agent: "codex", transport: "native", nativeSessionId: "t-2" }, title: "Asked in a terminal", workspacePath: "/home/me/u", busy: false };
  const codexStores = [{ id: "cli", name: "Codex CLI", resume: true, copyToContinue: false, importReadOnly: false }, { id: "desktop", name: "Codex desktop", resume: false, copyToContinue: true, importReadOnly: false }];
  render(<HistoryDialog agents={[codex]} offers={[{ agent: "codex", search: true, preview: true, resume: true, sources: codexStores }]} connected onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} initialSource={{ kind: "agent", agent: "codex" }}
    pages={{ "codex/cli": { sessions: [fromApp, fromTerminal], loading: false }, "codex/desktop": { sessions: [], loading: false } }} />);
  // WSL's list is its catalog alone; the app's thread in it still says whose it is.
  expect(screen.getByText("From the desktop app, the CLI and Synchord")).toBeTruthy();
  expect(list().getByRole("button", { name: /Asked in the app/ }).textContent).toContain("Desktop app · /home/me/t");
  expect(list().getByRole("button", { name: /Asked in a terminal/ }).textContent).not.toContain("Desktop app");
});

it("reads each store's first page once the window is open, to say how many it holds", () => {
  const onLoad = vi.fn().mockResolvedValue(undefined);
  render(<HistoryDialog agents={[antigravity]} offers={[agyOffer]} connected onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()}
    pages={{ antigravity: { sessions: [fromCli, onServer], loading: false }, "antigravity/cli": { sessions: [fromCli], loading: false } }} />);
  expect(onLoad).toHaveBeenCalledWith("antigravity", undefined, undefined, "server");
  expect(onLoad).toHaveBeenCalledWith("antigravity", undefined, undefined, "desktop");
  expect(onLoad).not.toHaveBeenCalledWith("antigravity", undefined, undefined, "cli");
  // Until it is chosen it is one row, like any other Agent, with what its stores hold so far.
  const group = within(screen.getByRole("group", { name: "Antigravity" }));
  expect(group.getAllByRole("button").map((button) => button.textContent)).toEqual(["Antigravity 1"]);
  expect(group.getByRole("button", { name: "Antigravity 1" }).getAttribute("aria-expanded")).toBe("false");
  fireEvent.click(group.getByRole("button", { name: "Antigravity 1" }));
  // A list none of whose stores was read yet has no number.
  expect(group.getAllByRole("button").map((button) => button.textContent)).toEqual(["Antigravity 1", "WSL 1", "This computer"]);
  expect(group.getByRole("button", { name: "WSL 1" }).getAttribute("aria-pressed")).toBe("true");
  // Choosing something else folds it again.
  fireEvent.click(sources().getByRole("button", { name: "All 0" }));
  expect(group.getAllByRole("button")).toHaveLength(1);
});

// Codex's desktop app keeps a store of its own on Windows: a copy continues where the host converts its
// folder for the Agents, or in one the person picks; a row with nothing to
// continue from says why.
it("copies a Codex desktop conversation into its folder converted for the Agents, or one the person picks", async () => {
  const codexStores = [
    { id: "cli", name: "Codex CLI", resume: true, copyToContinue: false, importReadOnly: false },
    { id: "desktop", name: "Codex desktop", resume: false, copyToContinue: true, importReadOnly: false },
  ];
  const offer = { agent: "codex" as const, search: true, preview: true, resume: true, sources: codexStores };
  const desktopRow = (id: string, title: string, more: Partial<NativeSessionSummary> = {}): NativeSessionSummary => ({ identity: { agent: "codex", transport: "native", nativeSessionId: `desktop:${id}` },
    title, busy: false, sourceId: "desktop", sourceName: "Codex desktop", sourceWorkspacePath: "C:\\Users\\me\\site", ...more });
  const work = desktopRow("1", "Desktop work", { archived: true });
  const elsewhere = desktopRow("2", "In another distro", { sourceWorkspacePath: "\\\\wsl.localhost\\Debian\\home\\me\\x" });
  const displayOnly = desktopRow("3", "Display only", { copyToContinueUnavailableReason: "This desktop entry retains display history but its original rollout/model context is missing; it can be previewed, but cannot be copied for continuation" });
  const cliRow: NativeSessionSummary = { identity: { agent: "codex", transport: "native", nativeSessionId: "thread-cli" }, title: "From the CLI", workspacePath: "/w", busy: false, sourceId: "cli" };
  vi.mocked(agentWorkspacePath).mockImplementation(async (path: string) => path === work.sourceWorkspacePath ? { ok: true, path: "/mnt/c/Users/me/site" } : { ok: false, message: "Selected WSL distro Debian" });
  vi.mocked(pickWorkspacePath).mockResolvedValue("/home/me/elsewhere");
  vi.mocked(callAgentd).mockImplementation(async (method: string, params?: unknown) => {
    const id = (params as { identity: NativeSessionSummary["identity"] }).identity.nativeSessionId;
    if (method === "nativeHistory.read") return { session: [work, elsewhere, displayOnly].find((row) => row.identity.nativeSessionId === id), events: events(1), historyComplete: true, notes: [] };
    if (method === "nativeHistory.continue") return { session: { sessionId: `copy-${id}` }, alreadyImported: false, copiedToContinue: true };
    return {};
  });
  const onContinue = vi.fn().mockResolvedValue(undefined);
  render(<HistoryDialog agents={[codex]} offers={[offer]} connected onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={onContinue} initialSource={{ kind: "agent", agent: "codex", sourceId: "desktop" }}
    pages={{ "codex/cli": { sessions: [cliRow], loading: false }, "codex/desktop": { sessions: [work, elsewhere, displayOnly], loading: false, notes: ["Indexed desktop history could not be read; available rollouts are still listed: locked"] } }} />);
  // An archived one says so on its row; what the service said of the store is shown.
  expect(list().getByRole("button", { name: /Desktop work/ }).textContent).toContain("Archived");
  expect(screen.getByText(/Indexed desktop history could not be read/)).toBeTruthy();

  fireEvent.click(list().getByRole("button", { name: /Desktop work/ }));
  await screen.findByText("Continues in /mnt/c/Users/me/site");
  expect(agentWorkspacePath).toHaveBeenLastCalledWith(work.sourceWorkspacePath);
  expect(screen.getByText(/From Codex's desktop app: a copy continues/)).toBeTruthy();
  await waitFor(() => expect((screen.getByRole("button", { name: "Continue as a copy" }) as HTMLButtonElement).disabled).toBe(false));
  fireEvent.click(screen.getByRole("button", { name: "Continue as a copy" }));
  await waitFor(() => expect(onContinue).toHaveBeenCalledWith({ sessionId: "copy-desktop:1" }, true));
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.continue", { identity: work.identity, workspacePath: "/mnt/c/Users/me/site" });

  // A folder the host cannot convert is asked of the person.
  fireEvent.click(list().getByRole("button", { name: /In another distro/ }));
  await screen.findByText("The folder it worked in cannot be used from here. Choose a folder to continue in.");
  await screen.findByText("Answer 1");
  expect((screen.getByRole("button", { name: "Continue as a copy" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Choose another folder…" }));
  await screen.findByText("Continues in /home/me/elsewhere");
  fireEvent.click(screen.getByRole("button", { name: "Continue as a copy" }));
  await waitFor(() => expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.continue", { identity: elsewhere.identity, workspacePath: "/home/me/elsewhere" }));

  // One the desktop app kept only for display is read, not copied.
  fireEvent.click(list().getByRole("button", { name: /Display only/ }));
  await screen.findByText(/cannot be copied for continuation/);
  await screen.findByText("Answer 1");
  expect((screen.getByRole("button", { name: "Continue as a copy" }) as HTMLButtonElement).disabled).toBe(true);
  expect(screen.queryByRole("button", { name: "Choose another folder…" })).toBeNull();
});

// Antigravity's desktop app on Windows, read by the service in WSL from the
// folder the host names: its folder is converted as Codex
// desktop's, for a copy and for a read-only save alike.
it("saves or copies an Antigravity desktop conversation in its folder converted for the Agents", async () => {
  const onWindows: NativeSessionSummary = { identity: { agent: "antigravity", transport: "native", nativeSessionId: "desktop:d1" }, title: "On Windows",
    busy: false, sourceId: "desktop", sourceName: "Antigravity desktop", sourceWorkspacePath: "C:\\Users\\me\\site" };
  vi.mocked(agentWorkspacePath).mockResolvedValue({ ok: true, path: "/mnt/c/Users/me/site" });
  vi.mocked(callAgentd).mockImplementation(async (method: string) => {
    if (method === "nativeHistory.read") return { session: onWindows, events: events(1), historyComplete: true, notes: [] };
    if (method === "nativeHistory.import") return { session: { sessionId: "saved-d1" }, alreadyImported: false };
    return {};
  });
  const onContinue = vi.fn().mockResolvedValue(undefined);
  render(<HistoryDialog agents={[antigravity]} offers={[agyOffer]} connected onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={onContinue} initialSource={{ kind: "agent", agent: "antigravity", sourceId: "desktop" }}
    pages={{ "antigravity/cli": { sessions: [], loading: false }, "antigravity/server": { sessions: [], loading: false }, "antigravity/desktop": { sessions: [onWindows], loading: false } }} />);
  fireEvent.click(list().getByRole("button", { name: /On Windows/ }));
  await screen.findByText("Continues in /mnt/c/Users/me/site");
  expect(agentWorkspacePath).toHaveBeenLastCalledWith("C:\\Users\\me\\site");
  // Codex's words are Codex's alone.
  expect(screen.queryByText(/From Codex's desktop app/)).toBeNull();
  await waitFor(() => expect((screen.getByRole("button", { name: "Save read-only history" }) as HTMLButtonElement).disabled).toBe(false));
  fireEvent.click(screen.getByRole("button", { name: "Save read-only history" }));
  await waitFor(() => expect(onContinue).toHaveBeenCalledWith({ sessionId: "saved-d1" }, false));
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.import", { identity: onWindows.identity, workspacePath: "/mnt/c/Users/me/site" });
});

it("names a saved conversation with nothing said yet, and lists it last", () => {
  // Its folder's name stood for its title, among others of the same.
  render(view([saved("empty", { title: "", updatedAtUnixMs: 1_790_000_900_000 }), pagination]));
  const rows = list().getAllByRole("button");
  expect(rows.map((row) => row.querySelector("strong")?.textContent)).toEqual(["Order pagination", "Empty conversation"]);
  expect(rows[1].textContent).toContain("shop");
});

it("says that Codex's desktop store holds this computer's conversations only", () => {
  const desktop: NativeSessionSummary = { identity: { agent: "codex", transport: "native", nativeSessionId: "desktop:0199aaaa-0000-7000-8000-000000000003" }, title: "Desktop thread", sourceWorkspacePath: "C:\\work", busy: false, sourceId: "desktop", sourceName: "Codex desktop" };
  const offers = [{ agent: "codex" as const, search: false, preview: true, resume: true, sources: [
    { id: "cli", name: "Codex CLI", resume: true, copyToContinue: false, importReadOnly: false },
    { id: "desktop", name: "Codex desktop", resume: false, copyToContinue: true, importReadOnly: false, deletionUnavailableReason: "Codex desktop history is read-only at its original store" },
  ] }];
  render(view([], { agents: [codex], offers, initialSource: { kind: "agent", agent: "codex", sourceId: "desktop" }, pages: { "codex/desktop": { sessions: [desktop], loading: false } } }));
  expect(screen.getByText("This computer's conversations only, not its ChatGPT ones in the cloud.")).toBeTruthy();
  expect(list().getByRole("button", { name: /Desktop thread/ })).toBeTruthy();
});

/**
 * Several at once: chosen
 * with a click, a run with Shift, archived or deleted together; deleting is
 * asked once, and what failed stays chosen and is named.
 */
it("archives or deletes several of Synchord's conversations at once, asking once before deleting", async () => {
  const cart = saved("c", { title: "Cart totals", updatedAtUnixMs: 1_790_000_100_000 });
  const onArchiveSaved = vi.fn().mockResolvedValue(undefined);
  const onDeleteSaved = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false);
  render(view([pagination, forms, cart], { onArchiveSaved, onDeleteSaved }));
  fireEvent.click(screen.getByRole("button", { name: "Select" }));
  // Choosing reads nothing.
  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  fireEvent.click(list().getByRole("button", { name: /Cart totals/ }), { shiftKey: true });
  expect(screen.getByText("3 selected")).toBeTruthy();
  expect(callAgentd).not.toHaveBeenCalled();
  fireEvent.click(list().getByRole("button", { name: /Login form checks/ }));
  fireEvent.click(screen.getByRole("button", { name: "Archive 2" }));
  await waitFor(() => expect(onArchiveSaved).toHaveBeenCalledTimes(2));
  expect(onArchiveSaved).toHaveBeenCalledWith(pagination, true);
  expect(onArchiveSaved).toHaveBeenCalledWith(cart, true);
  expect((await screen.findByRole("status")).textContent).toContain("2 done.");

  fireEvent.click(list().getByRole("button", { name: /Order pagination/ }));
  fireEvent.click(list().getByRole("button", { name: /Cart totals/ }));
  fireEvent.click(screen.getByRole("button", { name: "Delete 2" }));
  const ask = screen.getByRole("alertdialog", { name: "Delete 2 conversations from Synchord?" });
  expect(onDeleteSaved).not.toHaveBeenCalled();
  fireEvent.click(within(ask).getByRole("button", { name: "Delete permanently" }));
  const said = await screen.findByRole("status");
  await waitFor(() => expect(said.textContent).toContain("Not done, still selected:"));
  expect(onDeleteSaved.mock.calls).toEqual([["a"], ["c"]]);
  expect(said.textContent).toContain("1 done.");
  expect(said.textContent).toContain("Cart totals");
  expect(screen.getByText("1 selected")).toBeTruthy();
  // Done: back to reading one at a time.
  fireEvent.click(screen.getByRole("button", { name: "Done" }));
  expect(screen.getByText("Select a conversation to read it.")).toBeTruthy();
});

it("names an Agent's lists, where they come from and each row's store in the reader's language", () => {
  render(<LocaleProvider locale="zh-Hans"><HistoryDialog agents={[antigravity]} offers={[agyOffer]} connected onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} initialSource={{ kind: "agent", agent: "antigravity" }}
    pages={{ "antigravity/cli": { sessions: [fromCli], loading: false }, "antigravity/server": { sessions: [onServer], loading: false }, "antigravity/desktop": { sessions: [], loading: false } }} /></LocaleProvider>);
  const group = within(screen.getByRole("group", { name: "Antigravity" }));
  expect(group.getAllByRole("button").map((button) => button.textContent)).toEqual(["Antigravity 2", "WSL 2", "此电脑 0"]);
  expect(screen.getByText("来源 · CLI 和 Synchord")).toBeTruthy();
  expect(list().getByRole("button", { name: /On the server/ }).textContent).toContain("Synchord · /agy");
});

it("folds an opened Agent on a second press and opens it on the next, and lists Antigravity's IDE conversations in its side's list", () => {
  const ide = { id: "ide", name: "Antigravity IDE", resume: false, copyToContinue: true, importReadOnly: true };
  const withIde = { ...agyOffer, sources: [...stores, ide] };
  const pages = (ideRows: NativeSessionSummary[]) => ({ "antigravity/cli": { sessions: [fromCli], loading: false }, "antigravity/server": { sessions: [], loading: false },
    "antigravity/desktop": { sessions: [], loading: false }, "antigravity/ide": { sessions: ideRows, loading: false } });
  const view = (ideRows: NativeSessionSummary[]) => <HistoryDialog agents={[antigravity]} offers={[withIde]} connected onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} initialSource={{ kind: "agent", agent: "antigravity" }} pages={pages(ideRows)} />;
  const { rerender } = render(view([]));
  const group = within(screen.getByRole("group", { name: "Antigravity" }));
  const agentRow = () => group.getByRole("button", { name: /^Antigravity/ });
  expect(group.getAllByRole("button").map((button) => button.textContent)).toEqual(["Antigravity 1", "WSL 1", "This computer 0"]);
  fireEvent.click(agentRow());
  expect(agentRow().getAttribute("aria-expanded")).toBe("false");
  expect(group.getAllByRole("button")).toHaveLength(1);
  // The list it showed stays in view while it is folded.
  expect(list().getByRole("button", { name: /From the CLI/ })).toBeTruthy();
  fireEvent.click(agentRow());
  expect(agentRow().getAttribute("aria-expanded")).toBe("true");
  rerender(view([row("i1", "In the IDE", "ide")]));
  expect(group.getAllByRole("button").map((button) => button.textContent)).toEqual(["Antigravity 2", "WSL 2", "This computer 0"]);
  expect(list().getByRole("button", { name: /In the IDE/ }).textContent).toContain("IDE · /agy");
});

