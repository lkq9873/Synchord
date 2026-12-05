// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { SessionEvent } from "../generated/SessionEvent";
import { LocaleProvider } from "../locale";
import type { PhonePending, PhoneSessionSummary, PhoneState, PhoneWorkflowSummary } from "../phoneContract";
import { PhoneRpcError, type Gateway } from "./gateway";
import { PairingScreen, deviceKind } from "./PairingScreen";
import { SessionList } from "./SessionList";
import { SessionScreen } from "./SessionScreen";
import type { PhoneSocket } from "./socket";

afterEach(() => { cleanup(); location.hash = ""; vi.unstubAllGlobals(); });

const summary = (overrides: Partial<PhoneSessionSummary> = {}): PhoneSessionSummary => ({
  sessionId: "s1", workspaceRoot: "root-1", workspacePath: "/home/you/projects/site", agent: "codex", agentVersion: "0.160.0",
  transport: "native", title: "Fix the login page", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: Date.now() - 60_000,
  runtime: "ready", live: true, pending: { approvals: 0, inputs: 0 },
  actions: { start: { available: true }, cancel: { available: false }, steer: { available: false } },
  ...overrides,
} as PhoneSessionSummary);

const stateWith = (sessions: PhoneSessionSummary[]): PhoneState => ({
  revision: 1, service: { connected: true, connectionId: "c1" },
  catalog: { projects: [{ workspaceRoot: "root-1", workspacePath: "/home/you/projects/site", lastOpenedAtUnixMs: 1 }], sessions } as unknown as PhoneState["catalog"],
  pending: [], tasks: [], workflows: { revision: 0, observing: false, runs: [] },
});

describe("pairing a phone", () => {
  it("takes the code a QR link carried out of the address, and pairs with it", async () => {
    history.replaceState(null, "", "/phone/#pair=ABCDEFGHJKMN");
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({ device: { id: "d1", name: "My phone" }, token: "secret", serverId: "srv", protocolVersion: 1 }), { status: 201 }));
    vi.stubGlobal("fetch", fetchMock);
    const onPaired = vi.fn(async () => undefined);
    render(<LocaleProvider locale="en"><PairingScreen onPaired={onPaired} /></LocaleProvider>);
    const code = await screen.findByDisplayValue("ABCD-EFGH-JKMN");
    expect(location.hash).toBe("");
    expect(code).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Name for this phone"), { target: { value: "My phone" } });
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await waitFor(() => expect(onPaired).toHaveBeenCalledWith({ token: "secret", deviceId: "d1", name: "My phone", serverId: "srv" }));
  });

  it("names the phone after its kind until its owner says", () => {
    expect(deviceKind("Phone", "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)")).toBe("iPhone");
    // iPadOS asks for desktop pages.
    expect(deviceKind("Phone", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", 5)).toBe("iPad");
    expect(deviceKind("Phone", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", 0)).toBe("Phone");
    expect(deviceKind("手机", "Mozilla/5.0 (Linux; Android 15; Pixel 9)")).toBe("Android");
  });

  it("says when a code is no good", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "invalid_pairing_code", message: "x" } }), { status: 401 })));
    render(<LocaleProvider locale="zh-Hans"><PairingScreen onPaired={vi.fn()} /></LocaleProvider>);
    fireEvent.change(screen.getByLabelText("配对码"), { target: { value: "abcdefghjkmn" } });
    fireEvent.click(screen.getByRole("button", { name: "连接" }));
    expect((await screen.findByRole("alert")).textContent).toContain("配对码 5 分钟内有效");
  });
});

describe("the conversations on the phone", () => {
  it("lists each with its state, and what waits for the person first", () => {
    const pending: PhonePending[] = [{ kind: "approval", requestId: "r1", request: { sessionId: "s2", turnId: "t", approvalId: "a", title: "Run npm test", options: [] } } as PhonePending];
    const onOpen = vi.fn();
    render(<LocaleProvider locale="en"><SessionList
      onOpen={onOpen}
      onSettings={vi.fn()}
      pending={pending}
      state={stateWith([
        summary(),
        summary({ sessionId: "s2", agent: "claude", title: "Write the docs", activeTurnId: "t", pending: { approvals: 1, inputs: 0 } }),
        summary({ sessionId: "s3", agent: "grok", title: "Old one", archived: true, live: false }),
      ])}
    /></LocaleProvider>);
    const rows = screen.getAllByRole("listitem");
    expect(rows).toHaveLength(2);
    expect(within(rows[0]).getByText("Idle")).toBeTruthy();
    expect(within(rows[0]).getByText("site")).toBeTruthy();
    expect(within(rows[1]).getByText("1 waiting for you")).toBeTruthy();
    // The banner comes first, before the conversations.
    fireEvent.click(screen.getAllByRole("button", { name: /1 waiting for you/ })[0]);
    expect(onOpen).toHaveBeenCalledWith("s2");
    fireEvent.click(screen.getByRole("button", { name: "Show archived" }));
    expect(screen.getAllByRole("listitem")).toHaveLength(3);
  });

  it("waits for the computer rather than saying there is nothing", () => {
    render(<LocaleProvider locale="en"><SessionList onOpen={vi.fn()} onSettings={vi.fn()} pending={[]} state={undefined} /></LocaleProvider>);
    expect(screen.getByText("Waiting for your computer…")).toBeTruthy();
  });
});

describe("one conversation on the phone", () => {
  const events: SessionEvent[] = [
    { sessionId: "s1", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Why does login fail?", attachments: [] } },
    { sessionId: "s1", seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "The session cookie is never set." } },
    { sessionId: "s1", seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
  ] as SessionEvent[];

  function fakes() {
    const rpc = vi.fn(async (method: string): Promise<unknown> => {
      if (method === "session.inspect") return { session: summary(), snapshot: { workspacePath: "/home/you/projects/site", turns: [] }, live: true };
      if (method === "session.events") return { events, hasMore: false, snapshotSeq: 0, compactedPrefixOmitted: false };
      return {};
    });
    const gateway = { rpc } as unknown as Gateway;
    const socket = { generation: 1, open: true, watch: vi.fn(async () => ({ sessionIds: ["s1"], heads: { s1: 3 } })), unwatch: vi.fn(async () => ({ sessionIds: [] })) } as unknown as PhoneSocket;
    return { rpc, gateway, socket };
  }

  it("shows the conversation read from the computer, and says so when the computer takes nothing from this phone", async () => {
    const { gateway, socket } = fakes();
    render(<LocaleProvider locale="en"><SessionScreen connection={undefined} feeds={new Set()} gateway={gateway} onBack={vi.fn()} operations={false}
      pending={[]} sessionId="s1" socket={socket} state={stateWith([summary()])} /></LocaleProvider>);
    expect(await screen.findByText("The session cookie is never set.")).toBeTruthy();
    expect(screen.getByText("Why does login fail?")).toBeTruthy();
    expect(screen.getByText(/is not taking messages or answers from it right now/)).toBeTruthy();
    expect(screen.queryByRole("textbox", { name: "Message" })).toBeNull();
  });

  it("sends a message and answers an approval when the computer takes them", async () => {
    const { gateway, socket, rpc } = fakes();
    const pending: PhonePending[] = [{ kind: "approval", requestId: "req-1", request: { sessionId: "s1", turnId: "t2", approvalId: "a1", title: "Run npm test",
      options: [{ optionId: "allow_once", label: "Allow once" }, { optionId: "deny", label: "Deny" }] } } as PhonePending];
    render(<LocaleProvider locale="en"><SessionScreen connection={undefined} feeds={new Set()} gateway={gateway} onBack={vi.fn()} operations
      pending={pending} sessionId="s1" socket={socket} state={stateWith([summary()])} /></LocaleProvider>);
    await screen.findByText("The session cookie is never set.");
    fireEvent.click(screen.getByRole("button", { name: "Allow once" }));
    await waitFor(() => expect(rpc).toHaveBeenCalledWith("approval.respond", { requestId: "req-1", response: { optionId: "allow_once" } }, expect.any(String)));
    fireEvent.change(screen.getByRole("textbox", { name: "Message" }), { target: { value: "Fix it, please." } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Send" })); });
    expect(rpc).toHaveBeenCalledWith("turn.start", { sessionId: "s1", prompt: "Fix it, please." }, expect.any(String));
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message" }).value).toBe("");
  });

  it("keeps the words when the computer could not be reached, and sends them again as the same command", async () => {
    const { gateway, socket, rpc } = fakes();
    const answered = rpc.getMockImplementation()!;
    let reachable = false;
    rpc.mockImplementation(async (method: string) => {
      if (method === "turn.start" && !reachable) throw new TypeError("Load failed");
      return method === "turn.start" ? { turnId: "t2" } : answered(method);
    });
    render(<LocaleProvider locale="en"><SessionScreen connection={undefined} feeds={new Set()} gateway={gateway} onBack={vi.fn()} operations
      pending={[]} sessionId="s1" socket={socket} state={stateWith([summary()])} /></LocaleProvider>);
    await screen.findByText("The session cookie is never set.");
    const box = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message" });
    fireEvent.change(box, { target: { value: "Fix it, please." } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Send" })); });
    expect(screen.getByRole("alert").textContent).toBe("Load failed");
    expect(box.value).toBe("Fix it, please.");
    reachable = true;
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Send" })); });
    const sends = rpc.mock.calls.filter(([method]) => method === "turn.start") as unknown as Array<[string, unknown, string]>;
    expect(sends).toHaveLength(2);
    expect(sends[1][2]).toBe(sends[0][2]);
    expect(box.value).toBe("");
  });

  it("says when a running turn did not take the words or the stop, and keeps the words", async () => {
    const { gateway, socket, rpc } = fakes();
    const answered = rpc.getMockImplementation()!;
    rpc.mockImplementation(async (method: string) => method === "turn.steer" ? { accepted: false } : method === "turn.cancel" ? { cancelled: false } : answered(method));
    const running = summary({ activeTurnId: "t9", actions: { start: { available: false }, cancel: { available: true }, steer: { available: true } } });
    render(<LocaleProvider locale="en"><SessionScreen connection={undefined} feeds={new Set()} gateway={gateway} onBack={vi.fn()} operations
      pending={[]} sessionId="s1" socket={socket} state={stateWith([running])} /></LocaleProvider>);
    await screen.findByText("The session cookie is never set.");
    const box = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message" });
    fireEvent.change(box, { target: { value: "Also the tests." } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Send into this turn" })); });
    expect(rpc).toHaveBeenCalledWith("turn.steer", { sessionId: "s1", turnId: "t9", prompt: "Also the tests." }, expect.any(String));
    expect(screen.getByRole("alert").textContent).toBe("The turn ended before this reached it. Send it again as a new message.");
    expect(box.value).toBe("Also the tests.");
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Stop" })); });
    expect(rpc).toHaveBeenCalledWith("turn.cancel", { sessionId: "s1", turnId: "t9" }, expect.any(String));
    expect(screen.getByRole("alert").textContent).toBe("Nothing was stopped: that turn had already ended.");
  });
});

describe("the desktop's workflows on the phone", () => {
  const workflow = (overrides: Partial<PhoneWorkflowSummary> = {}): PhoneWorkflowSummary => ({
    id: "run-1", name: "Login fix", updatedAtUnixMs: 2, status: "running", currentStepIndex: 1, canStop: true,
    steps: [
      { id: "st1", role: "implement", sessionId: "s1", status: "succeeded", turnId: "t1" },
      { id: "st2", role: "review", sessionId: "s2", status: "running", turnId: "t2" },
    ],
    ...overrides,
  });
  const withRuns = (workflows: PhoneState["workflows"]): PhoneState => ({
    ...stateWith([summary(), summary({ sessionId: "s2", agent: "claude", title: "Review the login fix" })]), workflows,
  });

  it("shows where a run stands and stops it as it was seen", async () => {
    const rpc = vi.fn(async () => ({ accepted: true }));
    const onOpen = vi.fn();
    render(<LocaleProvider locale="en"><SessionList onOpen={onOpen} onSettings={vi.fn()} pending={[]}
      state={withRuns({ revision: 7, observing: true, runs: [workflow(), workflow({ id: "run-0", name: "Old one", status: "completed", canStop: false })] })}
      workflows={{ gateway: { rpc } as unknown as Gateway, operations: true }} /></LocaleProvider>);
    const section = within(screen.getByRole("region", { name: "Taking turns" }));
    // One finished is the desktop's to look back on.
    expect(section.queryByText("Old one")).toBeNull();
    expect(section.getByText("Step 2 of 2 · Review · Running")).toBeTruthy();
    fireEvent.click(section.getByRole("button", { name: /Login fix/ }));
    expect(onOpen).toHaveBeenCalledWith("s2");
    await act(async () => { fireEvent.click(section.getByRole("button", { name: "Stop" })); });
    expect(rpc).toHaveBeenCalledWith("workflow.stop", { runId: "run-1", workflowRevision: 7 }, expect.any(String));
  });

  it("offers no stop for what the desktop is not reporting, and says a run changed", async () => {
    const rpc = vi.fn(async () => { throw new PhoneRpcError(-32044, "This workflow cannot be stopped from its current observation. Refresh the task panel."); });
    const view = (state: PhoneState, operations = true) => <LocaleProvider locale="en"><SessionList onOpen={vi.fn()} onSettings={vi.fn()} pending={[]} state={state}
      workflows={{ gateway: { rpc } as unknown as Gateway, operations }} /></LocaleProvider>;
    const { rerender } = render(view(withRuns({ revision: 8, observing: false, unavailableReason: "The desktop workbench is unavailable.",
      runs: [workflow({ canStop: false, stopReason: "The desktop workbench is unavailable." })] })));
    expect(screen.getByText(/is not reporting these right now/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
    // Nor when the computer takes no actions from this phone.
    rerender(view(withRuns({ revision: 9, observing: true, runs: [workflow()] }), false));
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
    rerender(view(withRuns({ revision: 9, observing: true, runs: [workflow()] })));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Stop" })); });
    expect(screen.getByRole("alert").textContent).toBe("This workflow changed on your computer. Look again, then stop it if it still runs.");
    // None under way: nothing is shown, and nothing is said of there being none.
    rerender(view(withRuns({ revision: 10, observing: true, runs: [] })));
    expect(screen.queryByRole("region", { name: "Taking turns" })).toBeNull();
  });
});
