// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionEvent } from "./generated/SessionEvent";
import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";
import { SideConversationPanel } from "./SideConversationPanel";
import { useSideConversations, type SideView } from "./useSideConversations";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const event = (seq: number, turnId: string, kind: SessionEvent["event"], sessionId = "side-1"): SessionEvent => ({ sessionId, seq, turnId, event: kind });
const started = (seq: number, turnId: string, prompt: string) => event(seq, turnId, { type: "turn_started", prompt, attachments: [] });
const said = (seq: number, turnId: string, text: string) => event(seq, turnId, { type: "agent_message_chunk", text });
const done = (seq: number, turnId: string) => event(seq, turnId, { type: "turn_completed", status: "completed", stop_reason: "end_turn" });
function side(events: SessionEvent[] = [], omitted = false) {
  return { parentSessionId: "parent", snapshot: { sessionId: "side-1" }, events, eventsOmitted: omitted };
}
function hook(connected = true) {
  const onError = vi.fn();
  const rendered = renderHook(({ on }) => useSideConversations({ connected: on, onError }), { initialProps: { on: connected } });
  return { ...rendered, onError };
}

describe("side conversations", () => {
  it("open with the question and take events that arrive before the answer", async () => {
    let answer!: (value: unknown) => void;
    vi.mocked(callAgentd).mockImplementation(() => new Promise((resolve) => { answer = resolve; }));
    const { result } = hook();
    let opened!: Promise<boolean>;
    act(() => { opened = result.current.open("parent", "what is this?"); });
    expect(callAgentd).toHaveBeenCalledWith("session.side.open", { sessionId: "parent", prompt: "what is this?" });
    // The notification outruns the open's answer.
    act(() => result.current.apply({ parentSessionId: "parent", event: said(2, "t1", "It is") }));
    await act(async () => { answer({ side: side([started(1, "t1", "what is this?")]), turnId: "t1" }); await opened; });
    const view = result.current.sides.parent;
    expect(view.sideSessionId).toBe("side-1");
    expect(view.events.map((item) => item.seq)).toEqual([1, 2]);
    expect(view.runningTurnId).toBe("t1");
    act(() => result.current.apply({ parentSessionId: "parent", event: done(3, "t1") }));
    expect(result.current.sides.parent.runningTurnId).toBeUndefined();
    expect(result.current.parentOf("side-1")).toBe("parent");
  });

  it("keep another side's events and repeats out, and end with the Agent's process", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ side: side([started(1, "t1", "q")]) });
    const { result } = hook();
    await act(async () => { await result.current.open("parent"); });
    expect(callAgentd).toHaveBeenCalledWith("session.side.open", { sessionId: "parent" });
    act(() => {
      result.current.apply({ parentSessionId: "parent", event: said(2, "t1", "a") });
      result.current.apply({ parentSessionId: "parent", event: said(2, "t1", "a") });
      result.current.apply({ parentSessionId: "parent", event: event(3, "t1", { type: "agent_message_chunk", text: "stale" }, "side-0") });
    });
    expect(result.current.sides.parent.events.map((item) => item.seq)).toEqual([1, 2]);
    act(() => result.current.apply({ parentSessionId: "parent", event: event(4, "t1", { type: "agent_exited", exit_code: 1 }) }));
    expect(result.current.sides.parent.ended).toBe("exited");
    expect(await result.current.ask("parent", "more?")).toBe(false);
  });

  it("ask follow-ups on the same side, stop them, and end the side on the service", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: side() }).mockResolvedValueOnce({ turnId: "t2" }).mockResolvedValue({});
    const { result } = hook();
    await act(async () => { await result.current.open("parent"); });
    await act(async () => { expect(await result.current.ask("parent", "and this?")).toBe(true); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.startTurn", { sessionId: "parent", sideSessionId: "side-1", prompt: "and this?" });
    expect(result.current.sides.parent.runningTurnId).toBe("t2");
    await act(async () => { await result.current.stop("parent"); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.cancelTurn", { sessionId: "parent", sideSessionId: "side-1", turnId: "t2" });
    await act(async () => { await result.current.close("parent"); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.close", { sessionId: "parent", sideSessionId: "side-1" });
    expect(result.current.sides.parent).toBeUndefined();
  });

  it("read what they missed after a reconnect, and are lost when the service no longer has them", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: side([started(1, "t1", "q")]) }).mockResolvedValueOnce({ side: side([said(2, "t1", "later")]) });
    const { result, rerender } = hook();
    await act(async () => { await result.current.open("parent"); });
    rerender({ on: false });
    rerender({ on: true });
    await waitFor(() => expect(result.current.sides.parent.events.map((item) => item.seq)).toEqual([1, 2]));
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.read", { sessionId: "parent", sideSessionId: "side-1", afterSeq: 1 });
    vi.mocked(callAgentd).mockRejectedValueOnce(new Error("This side conversation has closed or was lost when agentd restarted."));
    rerender({ on: false });
    rerender({ on: true });
    await waitFor(() => expect(result.current.sides.parent.ended).toBe("lost"));
  });

  it("open a saved side again where it was, and delete one for good", async () => {
    vi.mocked(callAgentd)
      .mockResolvedValueOnce({ side: { ...side([started(1, "t1", "kept"), done(2, "t1")]), retention: { type: "saved" } } })
      .mockResolvedValueOnce({ deleted: true });
    const { result } = hook();
    await act(async () => { expect(await result.current.reopen("parent", "side-1")).toBe(true); });
    expect(callAgentd).toHaveBeenCalledWith("session.side.reopen", { sessionId: "parent", sideSessionId: "side-1" });
    expect(result.current.sides.parent.retention).toEqual({ type: "saved" });
    expect(result.current.sides.parent.events.map((item) => item.seq)).toEqual([1, 2]);
    // One open beside a conversation at a time.
    expect(await result.current.reopen("parent", "side-2")).toBe(false);
    await act(async () => { expect(await result.current.remove("parent", "side-1")).toEqual({ deleted: true }); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.delete", { sessionId: "parent", sideSessionId: "side-1" });
    expect(result.current.sides.parent).toBeUndefined();
  });

  it("stay put away when closed, whatever the closing says after, until opened again", async () => {
    const kept = () => ({ side: { ...side([started(1, "t1", "kept"), done(2, "t1")]), retention: { type: "saved" } } });
    vi.mocked(callAgentd).mockResolvedValueOnce(kept()).mockResolvedValueOnce({ closed: true }).mockResolvedValue(kept());
    const { result } = hook();
    await act(async () => { await result.current.open("parent"); });
    await act(async () => { await result.current.close("parent"); });
    // A saved Codex side's process says it exited once the close is done
    // (seen in a release check): not a side to take up.
    await act(async () => { result.current.apply({ parentSessionId: "parent", event: event(3, "t1", { type: "agent_exited", exit_code: null }) }); });
    expect(result.current.sides.parent).toBeUndefined();
    expect(vi.mocked(callAgentd).mock.calls.some(([method]) => method === "session.side.read")).toBe(false);
    // Opened again from the list, its events are its own once more.
    await act(async () => { expect(await result.current.reopen("parent", "side-1")).toBe(true); });
    act(() => result.current.apply({ parentSessionId: "parent", event: started(3, "t2", "again") }));
    expect(result.current.sides.parent.runningTurnId).toBe("t2");
  });

  it("can be asked in again once opened again, its last run's exit in its replay", async () => {
    // As a saved Codex side comes back: the exit its put-away recorded, and the service running it again.
    const replay = [started(1, "t1", "kept"), done(2, "t1"), event(3, "t1", { type: "agent_exited", exit_code: null })];
    vi.mocked(callAgentd)
      .mockResolvedValueOnce({ side: { ...side(replay), snapshot: { sessionId: "side-1", runtime: "ready" }, retention: { type: "saved" } } })
      .mockResolvedValueOnce({ turnId: "t2" });
    const { result } = hook();
    await act(async () => { expect(await result.current.reopen("parent", "side-1")).toBe(true); });
    expect(result.current.sides.parent.ended).toBeUndefined();
    await act(async () => { expect(await result.current.ask("parent", "and now?")).toBe(true); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.startTurn", { sessionId: "parent", sideSessionId: "side-1", prompt: "and now?" });
    // A new exit still ends it.
    act(() => result.current.apply({ parentSessionId: "parent", event: event(4, "t2", { type: "agent_exited", exit_code: 1 }) }));
    expect(result.current.sides.parent.ended).toBe("exited");
  });

  it("says a side the service reports exited has ended, its exit in its replay", async () => {
    const replay = [started(1, "t1", "q"), event(2, "t1", { type: "agent_exited", exit_code: 1 })];
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: { ...side(replay), snapshot: { sessionId: "side-1", runtime: "exited" } } });
    const { result } = hook();
    await act(async () => { await result.current.discover("parent"); });
    expect(result.current.sides.parent.ended).toBe("exited");
  });

  it("put a saved side away when a restart closed it, rather than call it lost", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: { ...side([started(1, "t1", "q")]), retention: { type: "saved" } } }).mockResolvedValueOnce({});
    const { result, rerender } = hook();
    await act(async () => { await result.current.open("parent"); });
    rerender({ on: false });
    rerender({ on: true });
    await waitFor(() => expect(result.current.sides.parent).toBeUndefined());
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.current", { sessionId: "parent" });
  });

  it("take up a side this window did not open when it next speaks", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ side: side([started(1, "t1", "before the reload")]) });
    const { result } = hook();
    act(() => result.current.apply({ parentSessionId: "parent", event: said(2, "t1", "still answering") }));
    await waitFor(() => expect(result.current.sides.parent?.events.map((item) => item.seq)).toEqual([1, 2]));
    expect(callAgentd).toHaveBeenCalledWith("session.side.read", { sessionId: "parent", sideSessionId: "side-1", afterSeq: 0 });
  });
});

describe("finding a conversation's side (C6)", () => {
  it("takes up one this window lost, so a question goes to it", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: side([started(1, "t1", "before the reload"), said(2, "t1", "answer"), done(3, "t1")]) }).mockResolvedValueOnce({ turnId: "t2" });
    const { result } = hook();
    let found = false;
    await act(async () => { found = await result.current.discover("parent"); });
    expect(found).toBe(true);
    expect(callAgentd).toHaveBeenCalledWith("session.side.current", { sessionId: "parent" });
    expect(result.current.viewOf("parent")?.events.map((item) => item.seq)).toEqual([1, 2, 3]);
    // At once, before a render: the question must not be refused as sideless.
    await act(async () => { expect(await result.current.ask("parent", "and now?")).toBe(true); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.startTurn", { sessionId: "parent", sideSessionId: "side-1", prompt: "and now?" });
  });

  // A-016: a long side turn's start fell out of the bounded replay; the
  // service's snapshot still says it runs, so Stop stays offered.
  it("keeps a running turn whose start the replay no longer holds, and can stop it", async () => {
    const running = { ...side([said(900, "t9", "still going")], true), snapshot: { sessionId: "side-1", turns: [{ turnId: "t9", status: "running" }] } };
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: running }).mockResolvedValueOnce({});
    const { result } = hook();
    await act(async () => { await result.current.discover("parent"); });
    expect(result.current.viewOf("parent")?.runningTurnId).toBe("t9");
    await act(async () => { await result.current.stop("parent"); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.side.cancelTurn", { sessionId: "parent", sideSessionId: "side-1", turnId: "t9" });
    // One the replay shows ending is not revived by the snapshot read before it.
    const ended = { ...running, events: [said(900, "t9", "still going"), done(901, "t9")] };
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: ended });
    const other = hook();
    await act(async () => { await other.result.current.discover("parent"); });
    expect(other.result.current.viewOf("parent")?.runningTurnId).toBeUndefined();
  });

  it("does not take an empty answer for a lost side", async () => {
    // The service answers none while the parent runs a review.
    vi.mocked(callAgentd).mockResolvedValueOnce({ side: side([started(1, "t1", "q")]) }).mockResolvedValueOnce({});
    const { result } = hook();
    await act(async () => { await result.current.open("parent"); });
    let found = false;
    await act(async () => { found = await result.current.discover("parent"); });
    expect(found).toBe(true);
    expect(result.current.sides.parent.ended).toBeUndefined();
  });

  it("says there is none when the service has none", async () => {
    vi.mocked(callAgentd).mockResolvedValue({});
    const { result } = hook();
    let found = true;
    await act(async () => { found = await result.current.discover("parent"); });
    expect(found).toBe(false);
    expect(result.current.sides.parent).toBeUndefined();
  });
});

describe("the side conversation panel", () => {
  const view = (patch: Partial<SideView> = {}): SideView => ({ parentSessionId: "parent", sideSessionId: "side-1", events: [], eventsOmitted: false, ...patch });
  function show(value: SideView, onAsk = vi.fn(async () => true)) {
    const handlers = { onAsk, onStop: vi.fn(), onEnd: vi.fn(), onDelete: vi.fn(async () => true) };
    render(<LocaleProvider locale="en"><SideConversationPanel agentName="Codex" avatar={null} onCopy={() => undefined} onOpenReference={() => undefined} view={value} workspacePath="/w" {...handlers} /></LocaleProvider>);
    return handlers;
  }

  // Whether a side is kept is what the service says of it (`retention`), whichever Agent's it is: saved, Close puts it away.
  it("says a saved side chat is kept, put away by Close and deleted by Delete", async () => {
    const onDelete = vi.fn(async () => false);
    render(<LocaleProvider locale="zh-Hans"><SideConversationPanel agent="codex" agentName="Codex" avatar={null} onAsk={vi.fn(async () => true)} onCopy={() => undefined} onDelete={onDelete} onEnd={vi.fn()} onOpenReference={() => undefined} onStop={vi.fn()} view={view({ retention: { type: "saved" } })} workspacePath="/w" /></LocaleProvider>);
    expect(screen.getByText(/它跟着这段对话保存：「收起」后可以在这个标签里重新打开/)).toBeTruthy();
    expect(screen.queryByText(/也不会保存/)).toBeNull();
    expect(screen.getByRole("button", { name: "收起" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    const ask = screen.getByRole("group", { name: "永久删除这个旁支对话？" });
    await act(async () => { fireEvent.click(ask.querySelector("button.danger")!); });
    expect(onDelete).toHaveBeenCalled();
    // Refused, it is as it was.
    expect(screen.queryByRole("group", { name: "永久删除这个旁支对话？" })).toBeNull();
  });

  it("says why a temporary side chat is not kept, in the reader's language", () => {
    render(<LocaleProvider locale="zh-Hans"><SideConversationPanel agent="codex" agentName="Codex" avatar={null} onAsk={vi.fn(async () => true)} onCopy={() => undefined} onDelete={vi.fn(async () => true)} onEnd={vi.fn()} onOpenReference={() => undefined} onStop={vi.fn()} view={view({ retention: { type: "temporary", reason: "This is a read-only run; its side stays temporary and read-only." } })} workspacePath="/w" /></LocaleProvider>);
    expect(screen.getByText("不会保存：这是只读的运行，它的旁支也是临时、只读的。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "结束" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "删除" })).toBeNull();
  });

  it("says it is not saved, and asks with Enter", async () => {
    const { onAsk } = show(view());
    expect(screen.getByText(/Nothing here is saved/)).toBeTruthy();
    const box = screen.getByRole("textbox", { name: "Side question" });
    fireEvent.change(box, { target: { value: "why?" } });
    await act(async () => { fireEvent.keyDown(box, { key: "Enter" }); });
    expect(onAsk).toHaveBeenCalledWith("why?");
    expect((box as HTMLTextAreaElement).value).toBe("");
  });

  it("shows the answer as it streams, with Stop while it runs", () => {
    const { onStop } = show(view({ events: [started(1, "t1", "why?"), said(2, "t1", "Because the pool is not reused.")], runningTurnId: "t1" }));
    expect(screen.getByText("Because the pool is not reused.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(onStop).toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Ask" })).toBeNull();
  });

  it("says why it can no longer be used, and that a replay is incomplete", () => {
    const { onEnd } = show(view({ ended: "lost", eventsOmitted: true }));
    expect(screen.getByRole("status").textContent).toContain("lost when the service restarted");
    expect(screen.getByText(/dropped from memory/)).toBeTruthy();
    expect(screen.queryByRole("textbox")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "End" }));
    expect(onEnd).toHaveBeenCalled();
  });
});
