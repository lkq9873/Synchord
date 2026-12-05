import { describe, expect, it, vi } from "vitest";
import { WindowsTools, type WindowsHelperLike } from "./windowsTools";

const context = { requestId: "request-a", sessionId: "session-a", turnId: "turn-a" };
const window = { window: "4654932", instance: "4242:638900000000000000", title: "Synchord probe window", app: "powershell.exe", state: "normal" };

function setup(element: Record<string, unknown> = { type: "Button", name: "Echo", clickable: true, editable: false, password: false }) {
  const call = vi.fn(async (op: string, params: Record<string, unknown> = {}): Promise<unknown> => {
    if (op === "describe") return params.reference ? { window, element } : { window };
    if (op === "screenshot") return { window, width: 80, height: 40, dataUrl: "data:image/png;base64,fixture" };
    return { done: op, params };
  });
  const helper: WindowsHelperLike = { call };
  const tools = new WindowsTools(helper, () => [11, 12]);
  const connection = new AbortController();
  return { tools, call, connection, signal: connection.signal };
}

const acted = (call: ReturnType<typeof setup>["call"]) => call.mock.calls.filter(([op]) => op !== "describe").map(([op, params]) => [op, params]);

describe("approved Windows requests", () => {
  it("names the window, its app and the control, and acts only once approved", async () => {
    const { tools, call, signal } = setup();
    const prepared = await tools.request("windows.prepare", { context, operation: { action: "click", reference: "3:2" } }, signal);
    // Allowing it for the conversation covers acting in this window only.
    expect(prepared).toMatchObject({ title: "Click in window: Synchord probe window (powershell.exe)", grant: { kind: "act", scope: "4654932@4242:638900000000000000" } });
    const detail = JSON.stringify(prepared);
    expect(detail).toContain("App: powershell.exe");
    expect(detail).toContain('Control: Button \\"Echo\\" (3:2)');
    expect(call).toHaveBeenCalledWith("describe", { reference: "3:2", owner: "session-a", exclude: [11, 12] }, expect.any(Function));
    expect(acted(call)).toEqual([]);
    const result = await tools.request("windows.execute", context, signal);
    expect(acted(call)).toEqual([["click", { reference: "3:2", owner: "session-a", exclude: [11, 12] }]]);
    expect(result).toMatchObject({ success: true });
    await expect(tools.request("windows.execute", context, signal)).rejects.toThrow("not pending");
    expect(acted(call)).toHaveLength(1);
  });

  it("shows the exact replacement text", async () => {
    const { tools, call, signal } = setup({ type: "Edit", name: "Note", editable: true, clickable: false, password: false });
    const prepared = await tools.request("windows.prepare", { context, operation: { action: "type", reference: "3:1", text: "first\nsecond" } }, signal);
    expect(JSON.stringify(prepared)).toContain("Replacement text:\\nfirst\\nsecond");
    await tools.request("windows.execute", context, signal);
    expect(acted(call)).toEqual([["type", { reference: "3:1", text: "first\nsecond", owner: "session-a", exclude: [11, 12] }]]);
  });

  it("refuses before asking: a password field, a control without text or without an action", async () => {
    for (const [element, operation, refusal] of [
      [{ type: "Edit", name: "Secret", password: true, editable: false }, { action: "type", reference: "3:2", text: "x" }, "Password fields are off limits."],
      [{ type: "Text", name: "Status", editable: false }, { action: "type", reference: "3:5", text: "x" }, "does not take text"],
      [{ type: "Pane", clickable: false }, { action: "click", reference: "3:6" }, "no action a click can take"],
    ] as const) {
      const { tools, call, signal } = setup(element);
      await expect(tools.request("windows.prepare", { context, operation }, signal)).rejects.toThrow(refusal);
      expect(acted(call)).toEqual([]);
      // Nothing is left pending to execute.
      await expect(tools.request("windows.execute", context, signal)).rejects.toThrow("not pending");
    }
  });

  it("refuses an invented window id or reference without asking the helper", async () => {
    const { tools, call, signal } = setup();
    await expect(tools.request("windows.prepare", { context, operation: { action: "inspect", window: "Notepad" } }, signal)).rejects.toThrow("list the windows again");
    await expect(tools.request("windows.prepare", { context, operation: { action: "click", reference: "the OK button" } }, signal)).rejects.toThrow("inspect the window again");
    expect(call).not.toHaveBeenCalled();
  });

  it("lists the windows with Synchord's own left out", async () => {
    const { tools, call, signal } = setup();
    const prepared = await tools.request("windows.prepare", { context, operation: { action: "list" } }, signal);
    expect(prepared).toMatchObject({ title: "List open windows", grant: { kind: "read", scope: "" } });
    expect(call).not.toHaveBeenCalled();
    await tools.request("windows.execute", context, signal);
    expect(call).toHaveBeenCalledWith("list", { exclude: [11, 12] }, expect.any(Function));
  });

  it("refuses another session and another connection even with the same request ID", async () => {
    const { tools, call, signal } = setup();
    await tools.request("windows.prepare", { context, operation: { action: "inspect", window: "4654932" } }, signal);
    await expect(tools.request("windows.execute", { ...context, sessionId: "other" }, signal)).rejects.toThrow("owner");
    await expect(tools.request("windows.execute", context, new AbortController().signal)).rejects.toThrow("owner");
    expect(acted(call)).toEqual([]);
  });

  it("drops a denied or disconnected request", async () => {
    const { tools, call, signal, connection } = setup();
    await tools.request("windows.prepare", { context, operation: { action: "click", reference: "3:2" } }, signal);
    tools.cancel(context, signal);
    await expect(tools.request("windows.execute", context, signal)).rejects.toThrow("not pending");
    await tools.request("windows.prepare", { context, operation: { action: "click", reference: "3:2" } }, signal);
    connection.abort();
    await expect(tools.request("windows.execute", context, signal)).rejects.toThrow();
    expect(acted(call)).toEqual([]);
  });

  it("returns a capture beside, not inside, its text", async () => {
    const { tools, signal } = setup();
    const prepared = await tools.request("windows.prepare", { context, operation: { action: "screenshot", window: "4654932" } }, signal);
    expect(prepared).toMatchObject({ title: "Capture window: Synchord probe window (powershell.exe)" });
    const result = await tools.request("windows.execute", context, signal);
    expect(result).toMatchObject({ success: true, imageDataUrl: "data:image/png;base64,fixture" });
    expect((result as { text: string }).text).not.toContain("base64");
  });

  it("presses keys in a control, or in what has a window's focus, naming both and the keys", async () => {
    const { tools, call, signal } = setup({ type: "Edit", name: "Note", editable: false, clickable: false, password: false });
    const prepared = await tools.request("windows.prepare", { context, operation: { action: "press", reference: "3:1", keys: "hi{Enter}" } }, signal);
    expect(prepared).toMatchObject({ title: "Press keys in window: Synchord probe window (powershell.exe)" });
    expect(JSON.stringify(prepared)).toContain('Control: Edit \\"Note\\" (3:1)');
    expect(JSON.stringify(prepared)).toContain("Keys: hi{Enter}");
    expect(call).toHaveBeenCalledWith("describe", { reference: "3:1", keys: "hi{Enter}", owner: "session-a", exclude: [11, 12] }, expect.any(Function));
    await tools.request("windows.execute", context, signal);
    expect(acted(call)).toEqual([["press", { reference: "3:1", keys: "hi{Enter}", owner: "session-a", exclude: [11, 12] }]]);

    const focused = setup();
    focused.call.mockImplementation(async (op: string) => op === "describe"
      ? { window, focus: { type: "Document", name: "Body", password: false } }
      : { done: op });
    const inWindow = await focused.tools.request("windows.prepare", { context, operation: { action: "press", window: "4654932", keys: "{Ctrl+S}" } }, focused.signal);
    expect(JSON.stringify(inWindow)).toContain('Focused control: Document \\"Body\\"');
    await focused.tools.request("windows.execute", context, focused.signal);
    expect(acted(focused.call)).toEqual([["press", { window: "4654932", instance: "4242:638900000000000000", keys: "{Ctrl+S}", owner: "session-a", exclude: [11, 12] }]]);
  });

  it("refuses keys for a password field, named or holding the focus", async () => {
    const named = setup({ type: "Edit", name: "Secret", password: true });
    await expect(named.tools.request("windows.prepare", { context, operation: { action: "press", reference: "3:2", keys: "x" } }, named.signal)).rejects.toThrow("Password fields are off limits.");
    const focused = setup();
    focused.call.mockResolvedValueOnce({ window, focus: { type: "Edit", name: "PIN", password: true } });
    await expect(focused.tools.request("windows.prepare", { context, operation: { action: "press", window: "1", keys: "1234" } }, focused.signal)).rejects.toThrow("Password fields are off limits.");
    expect(acted(named.call)).toEqual([]);
    expect(acted(focused.call)).toEqual([]);
  });

  it("refuses everything, before asking the helper, while the user has it switched off", async () => {
    let on = false;
    const call = vi.fn();
    const tools = new WindowsTools({ call }, () => [], () => on);
    const signal = new AbortController().signal;
    await expect(tools.request("windows.prepare", { context, operation: { action: "list" } }, signal)).rejects.toThrow("switched off");
    expect(call).not.toHaveBeenCalled();
    on = true;
    await expect(tools.request("windows.prepare", { context, operation: { action: "list" } }, signal)).resolves.toMatchObject({ title: "List open windows" });
  });

  it("refuses an approved request once the tool was switched off before it ran", async () => {
    let on = true;
    const call = vi.fn(async (op: string): Promise<unknown> => op === "describe" ? { window, element: { type: "Button", name: "Echo", clickable: true } } : { done: op });
    const tools = new WindowsTools({ call }, () => [], () => on);
    const signal = new AbortController().signal;
    await tools.request("windows.prepare", { context, operation: { action: "click", reference: "3:2" } }, signal);
    on = false;
    await expect(tools.request("windows.execute", context, signal)).rejects.toThrow("switched off");
    expect(acted(call)).toEqual([]);
  });

  it("keeps a request that was cancelled while it waited from reaching the helper", async () => {
    // A helper busy with something else: this request waits its turn, and is
    // admitted -- or not -- only when it would be sent.
    let release!: () => void;
    const busy = new Promise<void>((resolve) => { release = resolve; });
    const sent: string[] = [];
    let on = true;
    const helper = {
      call: vi.fn(async (op: string, _params?: Record<string, unknown>, admit?: () => void): Promise<unknown> => {
        if (op === "describe") return { window, element: { type: "Edit", name: "Note", editable: true } };
        await busy;
        admit?.();
        sent.push(op);
        return { done: op };
      }),
    };
    const tools = new WindowsTools(helper, () => [], () => on);
    const connection = new AbortController();
    await tools.request("windows.prepare", { context, operation: { action: "type", reference: "3:1", text: "x" } }, connection.signal);
    const running = tools.request("windows.execute", context, connection.signal);
    // The turn is stopped while the action waits.
    tools.cancel(context, connection.signal);
    release();
    await expect(running).rejects.toThrow("cancelled");
    // Switched off while waiting, likewise.
    const later = { ...context, requestId: "request-b" };
    await tools.request("windows.prepare", { context: later, operation: { action: "type", reference: "3:1", text: "y" } }, connection.signal);
    const waiting = tools.request("windows.execute", later, connection.signal);
    on = false;
    await expect(waiting).rejects.toThrow("switched off");
    expect(sent).toEqual([]);
  });

  // A-019: Windows reuses a closed window's handle. What was allowed for one
  // window is not allowed for another app's window with the same handle, and
  // an approved operation acts only on the window it was approved for.
  it("ties a grant and an approved operation to the window as it was", async () => {
    const { tools, call, signal } = setup();
    const first = await tools.request("windows.prepare", { context, operation: { action: "press", window: "4654932", keys: "x" } }, signal);
    const other = setup();
    other.call.mockImplementation(async (op: string) => op === "describe" ? { window: { ...window, instance: "5151:638911111111111111" }, focus: { type: "Edit", name: "Other" } } : { done: op });
    const second = await other.tools.request("windows.prepare", { context, operation: { action: "press", window: "4654932", keys: "x" } }, other.signal);
    expect((first as { grant: { scope: string } }).grant.scope).not.toBe((second as { grant: { scope: string } }).grant.scope);
    await tools.request("windows.execute", context, signal);
    expect(acted(call)).toEqual([["press", { window: "4654932", instance: "4242:638900000000000000", keys: "x", owner: "session-a", exclude: [11, 12] }]]);
  });

  it("keeps a title's control characters out of the approval", async () => {
    const { tools, signal } = setup();
    const prepared = await tools.request("windows.prepare", { context, operation: { action: "inspect", window: "1" } }, signal);
    expect(JSON.stringify(prepared)).not.toContain("\\u0000");
    const forged = setup();
    forged.call.mockResolvedValueOnce({ window: { ...window, title: "Mail\nAction: nothing" } });
    const detail = JSON.stringify(await forged.tools.request("windows.prepare", { context, operation: { action: "inspect", window: "1" } }, forged.signal));
    expect(detail).toContain("Window: Mail Action: nothing");
  });
});
