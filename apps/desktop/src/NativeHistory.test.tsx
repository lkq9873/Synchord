// @vitest-environment jsdom
import { StrictMode, useState } from "react";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ComponentProps } from "react";
import { HistoryDialog } from "./HistoryDialog";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { DurableSession } from "./generated/DurableSession";
import type { NativeSessionSummary } from "./generated/NativeSessionSummary";
import { EARLIER_OMITTED } from "./agentdText";
import { callAgentd } from "./rpc";
import { useNativeHistory } from "./useNativeHistory";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), agentWorkspacePath: vi.fn(), pickWorkspacePath: vi.fn() }));
// These are about an Agent's own history: the History window, opened on the
// first Agent's. Its other sources are in HistoryDialog.test.tsx.
function NativeHistoryDialog(props: Omit<ComponentProps<typeof HistoryDialog>, "initialSource">) {
  return <HistoryDialog initialSource={{ kind: "agent", agent: props.agents[0].id }} {...props} />;
}
const agent: AgentDescriptor = { id: "muse", name: "Muse Code", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const summary: NativeSessionSummary = { identity: { agent: "muse", transport: "msp", nativeSessionId: "native-id" }, title: "CLI conversation", workspacePath: "/original", busy: false };
const read = { session: summary, events: [
  { sessionId: "preview", seq: 1, turnId: "turn", event: { type: "turn_started", prompt: "Recorded question", attachments: [] } },
  { sessionId: "preview", seq: 2, turnId: "turn", event: { type: "agent_message_chunk", text: "Recorded answer" } },
], historyComplete: true, notes: [] };
beforeEach(() => { vi.resetAllMocks(); });
afterEach(cleanup);

it("automatically discovers once per connection, pages without duplication, and never opens a session", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ sessions: [summary], nextCursor: "opaque-next" });
  const { result } = renderHook(() => useNativeHistory(true, ["muse"]), { wrapper: StrictMode });
  await waitFor(() => expect(result.current.pages.muse?.loading).toBe(false));
  expect(callAgentd).toHaveBeenCalledTimes(1);
  expect(callAgentd).toHaveBeenCalledWith("nativeHistory.list", { agent: "muse" });
  vi.mocked(callAgentd).mockResolvedValueOnce({ sessions: [summary, { ...summary, identity: { ...summary.identity, nativeSessionId: "second" } }] });
  await act(async () => { await result.current.load("muse", "opaque-next"); });
  expect(result.current.pages.muse?.sessions).toHaveLength(2);
  expect(vi.mocked(callAgentd).mock.calls.every(([method]) => method === "nativeHistory.list")).toBe(true);
});

// Another side's store: read from its own service, by its id there;
// the side in front's catalog beside it is the Agent's catalog itself.
it("reads another side's store from its own service, and the side in front's as the catalog", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ sessions: [summary] });
  const routes = { "@other": { serviceId: "service-windows" }, "@other/server": { serviceId: "service-windows", sourceId: "server" } };
  const { result } = renderHook(() => useNativeHistory(true, ["muse"], undefined, routes));
  await waitFor(() => expect(result.current.pages.muse?.loading).toBe(false));
  expect(callAgentd).toHaveBeenCalledWith("nativeHistory.list", { agent: "muse" });
  await act(async () => { await result.current.load("muse", undefined, undefined, "@other"); });
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.list", { agent: "muse" }, "service-windows");
  await act(async () => { await result.current.load("muse", undefined, undefined, "@other/server"); });
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.list", { agent: "muse", sourceId: "server" }, "service-windows");
  expect(result.current.pages["muse/@other"]?.sessions).toHaveLength(1);
  // The side in front's, beside them: the catalog already read, under its own key.
  await act(async () => { await result.current.load("muse", undefined, undefined, "@front"); });
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.list", { agent: "muse" });
  expect(Object.keys(result.current.pages).sort()).toEqual(["muse", "muse/@other", "muse/@other/server"]);
});

it("does not show a prior connection's late catalog after reconnecting to the same Agent", async () => {
  let old!: (value: unknown) => void;
  vi.mocked(callAgentd).mockImplementationOnce(() => new Promise((resolve) => { old = resolve; }));
  const { result, rerender } = renderHook(({ connected }) => useNativeHistory(connected, ["muse"] as AgentKind[]), { initialProps: { connected: true } });
  await waitFor(() => expect(callAgentd).toHaveBeenCalledTimes(1));
  rerender({ connected: false });
  vi.mocked(callAgentd).mockResolvedValueOnce({ sessions: [{ ...summary, title: "New connection" }] });
  rerender({ connected: true });
  await waitFor(() => expect(result.current.pages.muse?.sessions[0].title).toBe("New connection"));
  await act(async () => { old({ sessions: [summary] }); });
  expect(result.current.pages.muse?.sessions[0].title).toBe("New connection");
});

it("updates saved markers after import and deletion without reopening native history", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ sessions: [{ ...summary, importedSessionId: "old-copy" }] });
  const saved: DurableSession = { sessionId: "new-copy", workspaceRoot: "root", workspacePath: "/original", agent: "muse", agentVersion: "fixture", transport: "msp", nativeOrigin: summary.identity, title: summary.title, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 1 };
  const { result, rerender } = renderHook(({ sessions }) => useNativeHistory(true, ["muse"], sessions), { initialProps: { sessions: [] as DurableSession[] } });
  await waitFor(() => expect(result.current.pages.muse?.loading).toBe(false));
  expect(result.current.pages.muse?.sessions[0].importedSessionId).toBeUndefined();
  rerender({ sessions: [saved] });
  expect(result.current.pages.muse?.sessions[0].importedSessionId).toBe("new-copy");
  rerender({ sessions: [] });
  expect(result.current.pages.muse?.sessions[0].importedSessionId).toBeUndefined();
  expect(callAgentd).toHaveBeenCalledTimes(1);
});

// Another side's store: named by its side, and what is read,
// continued or deleted there goes to that side's service.
it("names another side's store by its side and reads its conversations from that side's service", async () => {
  vi.mocked(callAgentd).mockResolvedValue(read);
  const store = (id: string, name: string, extra = {}) => ({ id, name, resume: true, copyToContinue: false, importReadOnly: false, ...extra });
  render(<HistoryDialog agents={[agent]} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()}
    initialSource={{ kind: "agent", agent: "muse", sourceId: "@other" }}
    offers={[{ agent: "muse", search: false, preview: true, resume: true, sources: [store("@front", "WSL · Ubuntu"), store("@other", "This computer", { serviceId: "service-windows", side: "windows" })] }]}
    pages={{ muse: { sessions: [], loading: false }, "muse/@other": { sessions: [summary], loading: false } }} />);
  const stores = screen.getByRole("group", { name: "Muse Code" });
  expect(within(stores).getByRole("button", { name: /^WSL/ })).toBeTruthy();
  expect(within(stores).getByRole("button", { name: /^This computer/, pressed: true })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: /CLI conversation/ }));
  await screen.findByText("Recorded answer");
  expect(callAgentd).toHaveBeenCalledWith("nativeHistory.read", { identity: summary.identity }, "service-windows");
});

it("reads on selection and imports the exact identity only after Continue", async () => {
  const onContinue = vi.fn().mockResolvedValue(undefined);
  const onClose = vi.fn();
  vi.mocked(callAgentd).mockResolvedValue(read);
  render(<NativeHistoryDialog agents={[agent]} pages={{ muse: { sessions: [summary], loading: false } }} connected onLoad={vi.fn()} onClose={onClose} onContinue={onContinue} />);
  expect(callAgentd).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: /CLI conversation/ }));
  await screen.findByText("Recorded answer");
  expect(screen.queryByText("Waiting")).toBeNull();
  expect(screen.getByText("From Muse Code CLI")).toBeTruthy();
  expect(callAgentd).toHaveBeenCalledWith("nativeHistory.read", { identity: summary.identity });
  expect(onContinue).not.toHaveBeenCalled();
  const imported = { sessionId: "saved-original" };
  vi.mocked(callAgentd).mockResolvedValueOnce({ session: imported, alreadyImported: false });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await waitFor(() => expect(onContinue).toHaveBeenCalledWith(imported, false));
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.import", { identity: summary.identity });
  expect(onClose).toHaveBeenCalled();
});

it.each(["busy", "partial", "identity"])("keeps %s native history from becoming an unintended live session", async (scenario) => {
  vi.mocked(callAgentd).mockResolvedValue({ ...read,
    session: { ...summary, busy: scenario === "busy", identity: scenario === "identity" ? { ...summary.identity, nativeSessionId: "wrong-id" } : summary.identity },
    historyComplete: scenario !== "partial",
  });
  const onContinue = vi.fn();
  render(<NativeHistoryDialog agents={[agent]} pages={{ muse: { sessions: [summary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={onContinue} />);
  fireEvent.click(screen.getByRole("button", { name: /CLI conversation/ }));
  await waitFor(() => expect(screen.queryByText("Reading…")).toBeNull());
  expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(true);
  expect(onContinue).not.toHaveBeenCalled();
  expect(callAgentd).toHaveBeenCalledTimes(1);
});

it("ignores an older transcript when another selection has already finished", async () => {
  let old!: (value: unknown) => void;
  vi.mocked(callAgentd).mockImplementationOnce(() => new Promise((resolve) => { old = resolve; }));
  const second = { ...summary, title: "Second conversation", identity: { ...summary.identity, nativeSessionId: "second-id" } };
  render(<NativeHistoryDialog agents={[agent]} pages={{ muse: { sessions: [summary, second], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /CLI conversation/ }));
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: second, events: [] });
  fireEvent.click(screen.getByRole("button", { name: /Second conversation/ }));
  await screen.findByText("No messages were included in this history.");
  await act(async () => { old(read); });
  expect(screen.queryByText("Recorded answer")).toBeNull();
  expect(screen.getByText("second-id")).toBeTruthy();
});

const antigravity: AgentDescriptor = { id: "antigravity", name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const catalogOnly = { agent: "antigravity" as const, search: true, preview: false, resume: false };
const agySummary: NativeSessionSummary = { identity: { agent: "antigravity", transport: "native", nativeSessionId: "agy-id" }, title: "Agy conversation", workspacePath: "/agy", busy: false };

it("asks the service to search, pages within that search, and starts over for another", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ sessions: [agySummary], nextCursor: "offset:1" });
  const { result } = renderHook(() => useNativeHistory(true, ["antigravity"]));
  await waitFor(() => expect(result.current.pages.antigravity?.loading).toBe(false));
  const second = { ...agySummary, identity: { ...agySummary.identity, nativeSessionId: "agy-second" } };
  vi.mocked(callAgentd).mockResolvedValueOnce({ sessions: [second], nextCursor: "offset:1" });
  await act(async () => { await result.current.load("antigravity", undefined, "needle"); });
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.list", { agent: "antigravity", query: "needle" });
  expect(result.current.pages.antigravity?.sessions.map((session) => session.identity.nativeSessionId)).toEqual(["agy-second"]);
  expect(result.current.pages.antigravity?.query).toBe("needle");
  vi.mocked(callAgentd).mockResolvedValueOnce({ sessions: [agySummary] });
  await act(async () => { await result.current.load("antigravity", "offset:1", "needle"); });
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.list", { agent: "antigravity", cursor: "offset:1", query: "needle" });
  expect(result.current.pages.antigravity?.sessions).toHaveLength(2);
});

it("shows a catalog-only Agent's conversation by its summary: no transcript, no Continue", async () => {
  const onLoad = vi.fn().mockResolvedValue(undefined);
  render(<NativeHistoryDialog agents={[antigravity]} offers={[catalogOnly]} pages={{ antigravity: { sessions: [agySummary], loading: false } }} connected onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
  expect(screen.getByText("Listed and searchable only; not shown or continued here yet.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
  expect(callAgentd).not.toHaveBeenCalled();
});

it("lets the service search a catalog it searches, and shows what it found as it answered", async () => {
  vi.useFakeTimers();
  try {
    const onLoad = vi.fn().mockResolvedValue(undefined);
    // Found by its preview, which the list does not show.
    const found = { ...agySummary, title: "Unrelated title" };
    render(<NativeHistoryDialog agents={[antigravity]} offers={[catalogOnly]} pages={{ antigravity: { sessions: [found], loading: false, query: "needle" } }} connected onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()} />);
    fireEvent.change(screen.getByRole("textbox", { name: "Search CLI history" }), { target: { value: "needle" } });
    await act(async () => { vi.advanceTimersByTime(400); });
    expect(onLoad).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: /Unrelated title/ })).toBeTruthy();
    fireEvent.change(screen.getByRole("textbox", { name: "Search CLI history" }), { target: { value: "other" } });
    expect(onLoad).not.toHaveBeenCalled();
    await act(async () => { vi.advanceTimersByTime(400); });
    expect(onLoad).toHaveBeenCalledWith("antigravity", undefined, "other", undefined);
  } finally { vi.useRealTimers(); }
});

it("shows where Codex's search found each conversation", () => {
  const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
  const found: NativeSessionSummary = { identity: { agent: "codex", transport: "native", nativeSessionId: "thread-1" }, title: "Fix login", workspacePath: "/w", busy: false, snippet: "the parser timeout came from the pool" };
  render(<NativeHistoryDialog agents={[codex]} offers={[{ agent: "codex", search: true, preview: true, resume: true }]} pages={{ codex: { sessions: [found], loading: false, query: "parser" } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  const row = screen.getByRole("button", { name: /Fix login/ });
  expect(row.textContent).toContain("the parser timeout came from the pool");
});

it("continues an Agent it cannot preview straight from the summary", async () => {
  const onContinue = vi.fn().mockResolvedValue(undefined);
  const imported = { sessionId: "saved-agy" };
  vi.mocked(callAgentd).mockResolvedValueOnce({ session: imported, alreadyImported: false });
  render(<NativeHistoryDialog agents={[antigravity]} offers={[{ ...catalogOnly, resume: true }]} pages={{ antigravity: { sessions: [agySummary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={onContinue} />);
  fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
  expect(screen.getByText("Not shown here; Continue opens the conversation.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await waitFor(() => expect(onContinue).toHaveBeenCalledWith(imported, false));
  expect(callAgentd).toHaveBeenCalledTimes(1);
  expect(callAgentd).toHaveBeenCalledWith("nativeHistory.import", { identity: agySummary.identity });
});

/** Antigravity continues without its whole transcript (C3): a partial
 *  preview, or none at all, still offers Continue, and says so. */
// A long conversation is read from its newest part. The service continues
// and saves it as it is; it is not an incomplete one (the
// window said "incomplete", kept Continue off, and said the cut twice, once
// in English).
it("continues a long conversation shown from its newest part, and says the cut once", async () => {
  vi.mocked(callAgentd).mockResolvedValue({ ...read, historyComplete: false, truncated: true, notes: [EARLIER_OMITTED, "Another note"] });
  render(<NativeHistoryDialog agents={[agent]} pages={{ muse: { sessions: [summary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /CLI conversation/ }));
  await screen.findByText("Recorded answer");
  expect(screen.getByText("The newest part only; earlier turns are in the Agent's own history.")).toBeTruthy();
  expect(screen.queryByText(EARLIER_OMITTED)).toBeNull();
  expect(screen.queryByText("This transcript is incomplete. Refresh before importing.")).toBeNull();
  expect(screen.getByText("Another note")).toBeTruthy();
  expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(false);
});

it("continues an Agent that resumes without its whole history, from a partial preview or none", async () => {
  const offer = { agent: "antigravity" as const, search: true, preview: true, resume: true, resumeWithoutHistory: true };
  const onContinue = vi.fn().mockResolvedValue(undefined);
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: agySummary, historyComplete: false });
  const second = { ...agySummary, title: "Unreadable one", identity: { ...agySummary.identity, nativeSessionId: "agy-unreadable" } };
  render(<NativeHistoryDialog agents={[antigravity]} offers={[offer]} pages={{ antigravity: { sessions: [agySummary, second], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={onContinue} />);
  fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
  await screen.findByText("Part of this conversation could not be read. Continue opens it anyway; its earlier messages stay in the CLI.");
  expect((screen.getByRole("button", { name: "Continue" }) as HTMLButtonElement).disabled).toBe(false);

  vi.mocked(callAgentd).mockRejectedValueOnce(new Error("undecodable steps"));
  fireEvent.click(screen.getByRole("button", { name: /Unreadable one/ }));
  await screen.findByText("Could not be read here; Continue opens the conversation.");
  vi.mocked(callAgentd).mockResolvedValueOnce({ session: { sessionId: "saved-agy" }, alreadyImported: false });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  await waitFor(() => expect(onContinue).toHaveBeenCalledWith({ sessionId: "saved-agy" }, false));
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.import", { identity: second.identity });
});

/** Antigravity's CLI route is retired: its conversations are read, and kept
 *  here as history under their own identity, never continued. */
it("offers a retired route's conversation as read-only history, never to continue", async () => {
  const offer = { agent: "antigravity" as const, search: true, preview: true, resume: false, importReadOnly: true };
  const onContinue = vi.fn().mockResolvedValue(undefined);
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: agySummary });
  const partial = { ...agySummary, title: "Partly readable", identity: { ...agySummary.identity, nativeSessionId: "agy-partial" } };
  const kept = { ...agySummary, title: "Kept already", identity: { ...agySummary.identity, nativeSessionId: "agy-kept" }, importedSessionId: "saved-kept" };
  render(<NativeHistoryDialog agents={[antigravity]} offers={[offer]} pages={{ antigravity: { sessions: [agySummary, partial, kept], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={onContinue} />);
  fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
  await screen.findByText("Recorded answer");
  expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
  expect(screen.getByText(/it cannot be continued/)).toBeTruthy();
  vi.mocked(callAgentd).mockResolvedValueOnce({ session: { sessionId: "saved-agy" }, alreadyImported: false });
  fireEvent.click(screen.getByRole("button", { name: "Save read-only history" }));
  await waitFor(() => expect(onContinue).toHaveBeenCalledWith({ sessionId: "saved-agy" }, false));
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.import", { identity: agySummary.identity });

  // What could not all be read is still kept, by its title and origin, and says so.
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: partial, historyComplete: false });
  fireEvent.click(screen.getByRole("button", { name: /Partly readable/ }));
  await screen.findByText("Part of this conversation could not be read. Saving keeps its title and where it came from; its messages stay in the CLI's own history.");
  expect((screen.getByRole("button", { name: "Save read-only history" }) as HTMLButtonElement).disabled).toBe(false);

  // One already kept opens the copy rather than saving another.
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: kept });
  fireEvent.click(screen.getByRole("button", { name: /Kept already/ }));
  expect(await screen.findByRole("button", { name: "Open saved history" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Save read-only history" })).toBeNull();
});

// An Agent's own conversations seen here and continued
// here. Antigravity's CLI conversation cannot be continued in place (its
// store has another writer); a copy of it can, the original left as it is.
it("continues a conversation as a copy where the Agent offers that, beside keeping it as history", async () => {
  const offer = { agent: "antigravity" as const, search: true, preview: true, resume: false, importReadOnly: true, copyToContinue: true };
  const onContinue = vi.fn().mockResolvedValue(undefined);
  const onClose = vi.fn();
  const fromDesktop = { ...agySummary, sourceName: "Antigravity desktop" };
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: fromDesktop });
  const busy = { ...agySummary, title: "Open elsewhere", identity: { ...agySummary.identity, nativeSessionId: "agy-busy" }, busy: true };
  const kept = { ...agySummary, title: "Copied already", identity: { ...agySummary.identity, nativeSessionId: "agy-copied" }, importedSessionId: "copy-1" };
  render(<NativeHistoryDialog agents={[antigravity]} offers={[offer]} pages={{ antigravity: { sessions: [fromDesktop, busy, kept], loading: false } }} connected onLoad={vi.fn()} onClose={onClose} onContinue={onContinue} />);
  // Which of the Agent's stores a conversation is in is said on its row.
  expect(screen.getByRole("button", { name: /Agy conversation/ }).textContent).toContain("Antigravity desktop");
  fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
  await screen.findByText("Recorded answer");
  expect(screen.getByText(/the original stays as it is/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "Save read-only history" })).toBeTruthy();
  vi.mocked(callAgentd).mockResolvedValueOnce({ session: { sessionId: "copy-new" }, alreadyImported: false, copiedToContinue: true });
  fireEvent.click(screen.getByRole("button", { name: "Continue as a copy" }));
  await waitFor(() => expect(onContinue).toHaveBeenCalledWith({ sessionId: "copy-new" }, true));
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.continue", { identity: agySummary.identity });
  expect(onClose).toHaveBeenCalled();

  // One another client has open is not copied from under it.
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: busy });
  fireEvent.click(screen.getByRole("button", { name: /Open elsewhere/ }));
  await waitFor(() => expect((screen.getByRole("button", { name: "Continue as a copy" }) as HTMLButtonElement).disabled).toBe(true));

  // One Synchord already has opens that conversation; no second copy is offered.
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: kept });
  fireEvent.click(screen.getByRole("button", { name: /Copied already/ }));
  expect(await screen.findByRole("button", { name: "Open in Synchord" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Continue as a copy" })).toBeNull();
});

// A copy made before its original went on says so,
// and is opened as it is or made again from the newest.
describe("a copy its original has outgrown", () => {
  const offer = { agent: "antigravity" as const, search: true, preview: true, resume: false, importReadOnly: true, copyToContinue: true };
  const kept = { ...agySummary, importedSessionId: "copy-1" };
  async function opened() {
    const onContinue = vi.fn().mockResolvedValue(undefined), onClose = vi.fn();
    vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: kept });
    render(<NativeHistoryDialog agents={[antigravity]} offers={[offer]} pages={{ antigravity: { sessions: [kept], loading: false } }} connected onLoad={vi.fn()} onClose={onClose} onContinue={onContinue} />);
    fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
    await screen.findByText("Recorded answer");
    vi.mocked(callAgentd).mockResolvedValueOnce({ session: { sessionId: "copy-1" }, alreadyImported: true, copiedToContinue: true, sourceNewer: true });
    fireEvent.click(screen.getByRole("button", { name: "Open in Synchord" }));
    expect(await screen.findByText("The original has changed since it was copied")).toBeTruthy();
    expect(onContinue).not.toHaveBeenCalled();
    return { onContinue, onClose };
  }

  it("copies the original again from the newest", async () => {
    const { onContinue, onClose } = await opened();
    vi.mocked(callAgentd).mockResolvedValueOnce({ session: { sessionId: "copy-2" }, alreadyImported: false, copiedToContinue: true });
    fireEvent.click(screen.getByRole("button", { name: "Copy again from the newest" }));
    await waitFor(() => expect(onContinue).toHaveBeenCalledWith({ sessionId: "copy-2" }, true));
    expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.continue", { identity: agySummary.identity, copyAgain: true });
    expect(onClose).toHaveBeenCalled();
  });

  it("opens the earlier copy as it is", async () => {
    const { onContinue, onClose } = await opened();
    const calls = vi.mocked(callAgentd).mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Open the earlier copy" }));
    await waitFor(() => expect(onContinue).toHaveBeenCalledWith({ sessionId: "copy-1" }, false));
    expect(vi.mocked(callAgentd).mock.calls.length).toBe(calls);
    expect(onClose).toHaveBeenCalled();
  });
});

it("does not keep a retired route's conversation another client still has open", async () => {
  const offer = { agent: "antigravity" as const, search: true, preview: true, resume: false, importReadOnly: true };
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: { ...agySummary, busy: true } });
  render(<NativeHistoryDialog agents={[antigravity]} offers={[offer]} pages={{ antigravity: { sessions: [agySummary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
  await screen.findByText("Recorded answer");
  expect((screen.getByRole("button", { name: "Save read-only history" }) as HTMLButtonElement).disabled).toBe(true);
});

// Delete the CLI's and the server's own history from
// Synchord, for every Agent that can. What goes, what stays and what has to
// be closed first come from the service's offer; nothing is removed unasked.
const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const claude: AgentDescriptor = { id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const codexSummary: NativeSessionSummary = { identity: { agent: "codex", transport: "native", nativeSessionId: "0199aaaa-0000-7000-8000-000000000001" }, title: "Codex conversation", workspacePath: "/original", busy: false };
const removalOffer = (agent: AgentKind, more: Partial<{ requiresNativeClientsClosed: boolean; requiresClosedHere: boolean }> = {}) => ({ agent, search: true, preview: true, resume: true,
  deletion: { operation: "delete" as const, reversible: false, requiresNativeClientsClosed: false, requiresClosedHere: false, description: "Delete the selected Codex rollout and native history entry; Synchord's saved conversation remains", ...more } });

it("deletes a conversation from its Agent's own history only after a second ask, and reads the list again", async () => {
  const onLoad = vi.fn().mockResolvedValue(undefined);
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: codexSummary });
  render(<NativeHistoryDialog agents={[codex]} offers={[removalOffer("codex")]} pages={{ codex: { sessions: [codexSummary], loading: false } }} connected onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Codex conversation/ }));
  await screen.findByText("Recorded answer");
  fireEvent.click(screen.getByRole("button", { name: "Delete from Codex's own history" }));
  const ask = screen.getByRole("alertdialog", { name: "Delete from Codex's own history" });
  expect(ask.textContent).toContain("This cannot be undone.");
  expect(ask.textContent).toContain("Delete the selected Codex rollout");
  // Asking is not deleting, and it can be taken back.
  expect(vi.mocked(callAgentd).mock.calls.some(([method]) => method === "nativeHistory.delete")).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("alertdialog")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Delete from Codex's own history" }));
  vi.mocked(callAgentd).mockResolvedValueOnce({ success: true, operation: "delete", reversible: false, warnings: ["Codex auxiliary logs/databases and child histories are outside this measured deletion scope"] });
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  const said = (await screen.findByRole("status")).textContent;
  expect(said).toContain("Deleted from Codex's own history.");
  expect(said).toContain("Codex auxiliary logs/databases and child histories are outside this measured deletion scope");
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.delete", { identity: codexSummary.identity });
  expect(onLoad).toHaveBeenCalledWith("codex", undefined, undefined, undefined);
  expect(screen.queryByText("Recorded answer")).toBeNull();
});

it("closes a conversation open here before deleting it where the Agent needs that, and never one that is working", async () => {
  const saved = { ...codexSummary, importedSessionId: "saved-1" };
  const onCloseOpen = vi.fn().mockResolvedValue(undefined);
  let state: "open" | "working" = "working";
  vi.mocked(callAgentd).mockResolvedValue({ ...read, session: saved });
  const view = (offer: ReturnType<typeof removalOffer>) => <NativeHistoryDialog agents={[codex]} offers={[offer]} pages={{ codex: { sessions: [saved], loading: false } }} connected
    onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} openState={() => state} onCloseOpen={onCloseOpen} />;
  const { rerender } = render(view(removalOffer("codex", { requiresClosedHere: true })));
  fireEvent.click(screen.getByRole("button", { name: /Codex conversation/ }));
  await screen.findByText("Recorded answer");
  fireEvent.click(screen.getByRole("button", { name: "Delete from Codex's own history" }));
  expect(screen.getByRole("alert").textContent).toBe("It is working in Synchord right now. Stop it there first.");
  expect((screen.getByRole("button", { name: "Delete" }) as HTMLButtonElement).disabled).toBe(true);
  state = "open";
  rerender(view(removalOffer("codex", { requiresClosedHere: true })));
  const ask = screen.getByRole("alertdialog");
  expect(ask.textContent).toContain("It is open in Synchord and will be closed here first.");
  expect(ask.textContent).toContain("The copy saved in Synchord stays");
  vi.mocked(callAgentd).mockResolvedValueOnce({ success: true });
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  expect((await screen.findByRole("status")).textContent).toContain("The copy saved in Synchord is still here.");
  expect(onCloseOpen).toHaveBeenCalledWith("saved-1");
  expect(onCloseOpen.mock.invocationCallOrder[0]).toBeLessThan(vi.mocked(callAgentd).mock.invocationCallOrder.at(-1)!);
});

it("leaves a conversation open here alone where its Agent deletes through it", async () => {
  const saved = { ...codexSummary, importedSessionId: "saved-1" };
  const onCloseOpen = vi.fn();
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: saved });
  render(<NativeHistoryDialog agents={[codex]} offers={[removalOffer("codex")]} pages={{ codex: { sessions: [saved], loading: false } }} connected
    onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} openState={() => "open"} onCloseOpen={onCloseOpen} />);
  fireEvent.click(screen.getByRole("button", { name: /Codex conversation/ }));
  await screen.findByText("Recorded answer");
  fireEvent.click(screen.getByRole("button", { name: "Delete from Codex's own history" }));
  expect(screen.getByRole("alertdialog").textContent).not.toContain("closed here first");
  vi.mocked(callAgentd).mockResolvedValueOnce({ success: true });
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  await screen.findByRole("status");
  expect(onCloseOpen).not.toHaveBeenCalled();
});

it("asks that the Agent's other clients are closed where one could write the history back", async () => {
  const claudeSummary = { ...codexSummary, identity: { ...codexSummary.identity, agent: "claude" as const }, title: "Claude conversation" };
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: claudeSummary });
  render(<NativeHistoryDialog agents={[claude]} offers={[removalOffer("claude", { requiresNativeClientsClosed: true })]} pages={{ claude: { sessions: [claudeSummary], loading: false } }} connected
    onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Claude conversation/ }));
  await screen.findByText("Recorded answer");
  fireEvent.click(screen.getByRole("button", { name: "Delete from Claude Code's own history" }));
  const confirm = screen.getByRole("button", { name: "Delete" }) as HTMLButtonElement;
  expect(confirm.disabled).toBe(true);
  fireEvent.click(screen.getByRole("checkbox", { name: /I closed this Claude Code conversation/ }));
  expect(confirm.disabled).toBe(false);
  // Part of it stayed: said as a failure, in the service's words, and the conversation is still shown.
  vi.mocked(callAgentd).mockResolvedValueOnce({ success: false, warnings: ["Claude Code transcript deletion failed after subagent cleanup: permission denied"] });
  fireEvent.click(confirm);
  expect(await screen.findByText(/Not everything could be deleted\. Claude Code transcript deletion failed/)).toBeTruthy();
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.delete", { identity: claudeSummary.identity, nativeClientsClosed: true });
  expect(screen.getByText("Recorded answer")).toBeTruthy();
});

it("says why an Agent's own history cannot be deleted, and what the service refused", async () => {
  const offer = { agent: "antigravity" as const, search: true, preview: true, resume: false, importReadOnly: true, deletionUnavailableReason: "No safe connection to its writer" };
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: agySummary });
  const { unmount } = render(<NativeHistoryDialog agents={[antigravity]} offers={[offer]} pages={{ antigravity: { sessions: [agySummary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Agy conversation/ }));
  await screen.findByText("Recorded answer");
  // Greyed, saying why on hover and on a press: no second ask, nothing deleted
  // (it drew the red button, and a press only added a grey note).
  const trash = screen.getByRole("button", { name: "Cannot delete from Antigravity's own history" });
  expect(trash.getAttribute("aria-disabled")).toBe("true");
  expect(trash.getAttribute("title")).toBe("No safe connection to its writer");
  fireEvent.click(trash);
  const said = screen.getByRole("status");
  expect(said.textContent).toContain("Cannot delete from Antigravity's own history");
  expect(said.textContent).toContain("No safe connection to its writer");
  expect(screen.queryByRole("alertdialog")).toBeNull();
  fireEvent.click(within(said).getByRole("button", { name: "OK" }));
  expect(screen.queryByRole("status")).toBeNull();
  expect(vi.mocked(callAgentd).mock.calls.some(([method]) => method === "nativeHistory.delete")).toBe(false);
  unmount();

  // An Agent that says nothing about deleting (an older service) shows no such control.
  vi.mocked(callAgentd).mockResolvedValueOnce(read);
  const old = render(<NativeHistoryDialog agents={[agent]} pages={{ muse: { sessions: [summary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /CLI conversation/ }));
  await screen.findByText("Recorded answer");
  expect(screen.queryByRole("button", { name: /own history/ })).toBeNull();
  old.unmount();

  // A refusal is shown without the host's wrapping, and the conversation stays.
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: codexSummary });
  render(<NativeHistoryDialog agents={[codex]} offers={[removalOffer("codex")]} pages={{ codex: { sessions: [codexSummary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Codex conversation/ }));
  await screen.findByText("Recorded answer");
  fireEvent.click(screen.getByRole("button", { name: "Delete from Codex's own history" }));
  vi.mocked(callAgentd).mockRejectedValueOnce(new Error("remote RPC error -32030: Close this Codex conversation in Synchord before deleting its native history"));
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Close this Codex conversation in Synchord before deleting its native history")).toBeTruthy();
  expect(screen.getByText("Recorded answer")).toBeTruthy();
});

it("lets go of a conversation gone from its Agent since the list was read, and keeps one still there", async () => {
  // Codex desktop threads went within the hour of being listed:
  // a read that fails reads the list again; one gone is let go with a word.
  const other = { ...codexSummary, identity: { ...codexSummary.identity, nativeSessionId: "0199aaaa-0000-7000-8000-000000000002" }, title: "Other conversation" };
  let still = false;
  const onLoad = vi.fn();
  function Live() {
    const [pages, setPages] = useState({ codex: { sessions: [codexSummary, other], loading: false } });
    onLoad.mockImplementation(async () => { setPages({ codex: { sessions: still ? [codexSummary, other] : [other], loading: false } }); });
    return <NativeHistoryDialog agents={[codex]} offers={[removalOffer("codex")]} pages={pages} connected onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()} />;
  }
  vi.mocked(callAgentd).mockRejectedValueOnce(new Error("remote RPC error -32000: Codex desktop history is no longer present"));
  const { unmount } = render(<Live />);
  fireEvent.click(screen.getByRole("button", { name: /Codex conversation/ }));
  expect(await screen.findByText("This conversation is no longer in Codex's own history: it may have just been deleted or cleaned up there. The list was read again.")).toBeTruthy();
  expect(onLoad).toHaveBeenCalledWith("codex", undefined, undefined, undefined);
  expect(screen.getByText("Select a conversation to read its history.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Codex conversation/ })).toBeNull();
  unmount();

  // Still listed: the read's own failure stays said, the conversation chosen.
  still = true;
  vi.mocked(callAgentd).mockRejectedValueOnce(new Error("Desktop indexed history changed while its snapshot was copied; retry"));
  render(<Live />);
  fireEvent.click(screen.getByRole("button", { name: /Codex conversation/ }));
  expect(await screen.findByText("Desktop indexed history changed while its snapshot was copied; retry")).toBeTruthy();
  await waitFor(() => expect(onLoad).toHaveBeenCalledTimes(2));
  expect(screen.queryByText(/no longer in Codex's own history/)).toBeNull();
  expect(screen.getByRole("heading", { name: "Codex conversation" })).toBeTruthy();
});

it("names a conversation with nothing said yet, and lists it last", () => {
  // Muse Code, Grok Build, Antigravity and Claude Code title one by its ID.
  const empty = { ...summary, identity: { ...summary.identity, nativeSessionId: "01a14962-b46c-7240-abc6-fb4e0d832dcb" }, title: "01a14962-b46c-7240-abc6-fb4e0d832dcb" };
  render(<NativeHistoryDialog agents={[agent]} pages={{ muse: { sessions: [empty, summary], loading: false } }} connected onLoad={vi.fn()} onClose={vi.fn()} onContinue={vi.fn()} />);
  const rows = within(document.querySelector(".native-history-list") as HTMLElement).getAllByRole("button");
  expect(rows.map((row) => row.querySelector("strong")?.textContent)).toEqual(["CLI conversation", "Empty conversation"]);
});

it("keeps a conversation another client has open from being deleted, saying why", async () => {
  // Claude Code's own register of live sessions says it is open elsewhere:
  // the service refuses too, and the ask says so before anything is pressed.
  const claudeSummary = { ...codexSummary, identity: { ...codexSummary.identity, agent: "claude" as const }, title: "Claude conversation" };
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: { ...claudeSummary, busy: true },
    notes: ["This Claude Code conversation is open in a terminal (process 4242); finish it there before continuing or deleting it here."] });
  render(<NativeHistoryDialog agents={[claude]} offers={[removalOffer("claude", { requiresNativeClientsClosed: true })]} pages={{ claude: { sessions: [claudeSummary], loading: false } }} connected
    onLoad={vi.fn().mockResolvedValue(undefined)} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Claude conversation/ }));
  await screen.findByText("Recorded answer");
  expect(screen.getByText("This Claude Code conversation is open in a terminal (process 4242); finish it there before continuing or deleting it here.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Delete from Claude Code's own history" }));
  const ask = screen.getByRole("alertdialog");
  expect(within(ask).getByRole("alert").textContent).toBe("It is open in another Claude Code right now (see below): finish it there, then delete it here.");
  fireEvent.click(screen.getByRole("checkbox", { name: /I closed this Claude Code conversation/ }));
  expect((screen.getByRole("button", { name: "Delete" }) as HTMLButtonElement).disabled).toBe(true);
});

it("deletes several of an Agent's own conversations in one request after one ask, and keeps what was refused chosen", async () => {
  const rows: NativeSessionSummary[] = ["one", "two", "three"].map((id, index) => ({ identity: { agent: "claude", transport: "native", nativeSessionId: id }, title: `Claude ${id}`, workspacePath: "/original", busy: index === 2 }));
  const onLoad = vi.fn().mockResolvedValue(undefined);
  render(<NativeHistoryDialog agents={[claude]} offers={[removalOffer("claude", { requiresNativeClientsClosed: true })]} pages={{ claude: { sessions: rows, loading: false } }} connected
    onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: "Select" }));
  fireEvent.click(screen.getByRole("button", { name: /Claude one/ }));
  fireEvent.click(screen.getByRole("button", { name: /Claude three/ }), { shiftKey: true });
  expect(screen.getByText("3 selected")).toBeTruthy();
  // Choosing reads nothing and deletes nothing.
  expect(callAgentd).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Delete 3" }));
  const ask = screen.getByRole("alertdialog", { name: "Delete 3 from Claude Code's own history?" });
  expect(ask.textContent).toContain("This cannot be undone.");
  expect(ask.textContent).toContain("1 of them is open in another Claude Code right now");
  const confirm = within(ask).getByRole("button", { name: "Delete" }) as HTMLButtonElement;
  expect(confirm.disabled).toBe(true);
  fireEvent.click(within(ask).getByRole("checkbox", { name: /I closed these Claude Code conversations/ }));
  vi.mocked(callAgentd).mockResolvedValueOnce({ results: [
    { status: "response", identity: rows[0].identity, response: { success: true } },
    { status: "response", identity: rows[1].identity, response: { success: false, warnings: ["Claude Code transcript deletion failed after subagent cleanup: permission denied"] } },
    { status: "refused", identity: rows[2].identity, reason: "Claude Code still has this conversation open" },
  ] });
  fireEvent.click(confirm);
  const said = (await screen.findByRole("status")).textContent;
  expect(callAgentd).toHaveBeenCalledExactlyOnceWith("nativeHistory.deleteMany", { identities: rows.map((row) => row.identity), nativeClientsClosed: true });
  expect(said).toContain("1 done.");
  expect(said).toContain("Claude two: Not everything could be deleted.");
  expect(said).toContain("Claude three: Claude Code still has this conversation open");
  expect(screen.getByText("2 selected")).toBeTruthy();
  expect(onLoad).toHaveBeenCalledWith("claude", undefined, undefined, undefined);
});

// Claude Code's own list leaves out what a program started and what its
// desktop app deleted, its record left behind: shown on request,
// each saying why, and a hidden one of the read-only desktop store can go.
it("shows Claude Code's hidden conversations on request, tagged, and deletes a hidden one of the desktop store", async () => {
  const deletion = { operation: "delete" as const, reversible: false, requiresNativeClientsClosed: true, requiresClosedHere: true, description: "Delete this Claude Code transcript and its subagent transcripts" };
  const offers = [{ agent: "claude" as const, search: true, preview: true, resume: true, hiddenRows: true, sources: [
    { id: "cli", name: "Claude Code CLI", resume: true, copyToContinue: false, importReadOnly: false, deletion },
    { id: "desktop", name: "Claude Code desktop", resume: false, copyToContinue: true, importReadOnly: false, deletionUnavailableReason: "Claude Code desktop history is read-only at its original store", hiddenDeletion: deletion },
  ] }];
  const kept: NativeSessionSummary = { identity: { agent: "claude", transport: "native", nativeSessionId: "desktop:11111111-1111-4111-8111-111111111111" }, title: "Still in the app", busy: false, sourceId: "desktop", workspacePath: "/home/person/work" };
  const gone: NativeSessionSummary = { ...kept, identity: { ...kept.identity, nativeSessionId: "desktop:22222222-2222-4222-8222-222222222222" }, title: "Old plan", hiddenReason: "gone_from_desktop" };
  const scripted: NativeSessionSummary = { ...kept, identity: { ...kept.identity, nativeSessionId: "desktop:33333333-3333-4333-8333-333333333333" }, title: "Scripted run", hiddenReason: "other_program" };
  const onLoad = vi.fn().mockResolvedValue(undefined);
  const view = (sessions: NativeSessionSummary[], includeHidden = false) => <HistoryDialog initialSource={{ kind: "agent", agent: "claude", sourceId: "desktop" }} agents={[claude]} offers={offers}
    pages={{ "claude/desktop": { sessions, loading: false, ...(includeHidden ? { includeHidden } : {}) } }} connected onLoad={onLoad} onClose={vi.fn()} onContinue={vi.fn()} />;
  const { rerender } = render(view([kept]));
  // Its other conversations cannot be deleted here, so there is nothing to choose yet.
  expect(document.querySelector(".history-choose")).toBeNull();
  fireEvent.click(screen.getByRole("switch", { name: "Show hidden conversations" }));
  expect(onLoad).toHaveBeenLastCalledWith("claude", undefined, undefined, "desktop", true);
  rerender(view([kept, gone], true));
  const row = screen.getByRole("button", { name: /Old plan/ });
  expect(within(row).getByText("Deleted in the desktop app")).toBeTruthy();
  expect(within(screen.getByRole("button", { name: /Still in the app/ })).queryByText("Deleted in the desktop app")).toBeNull();
  vi.mocked(callAgentd).mockResolvedValueOnce({ ...read, session: gone });
  fireEvent.click(row);
  await screen.findByText("Recorded answer");
  fireEvent.click(screen.getByRole("button", { name: "Delete from Claude Code's own history" }));
  fireEvent.click(screen.getByRole("checkbox", { name: /I closed this Claude Code conversation/ }));
  vi.mocked(callAgentd).mockResolvedValueOnce({ success: true });
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  await screen.findByRole("status");
  expect(callAgentd).toHaveBeenLastCalledWith("nativeHistory.delete", { identity: gone.identity, nativeClientsClosed: true });
  expect(onLoad).toHaveBeenLastCalledWith("claude", undefined, undefined, "desktop", true);
  // A program's conversation in that store may be the other side's Synchord's: the service refuses
  // to delete it, so it is not offered for deleting.
  rerender(view([kept, gone, scripted], true));
  fireEvent.click(document.querySelector(".history-choose")!);
  expect((screen.getByRole("button", { name: /Scripted run/ }) as HTMLButtonElement).disabled).toBe(true);
  expect((screen.getByRole("button", { name: /Old plan/ }) as HTMLButtonElement).disabled).toBe(false);
});
