import { act, StrictMode, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PhoneConnection } from "../../../packages/phone-client/connection";
import { PhoneSessionResults } from "../../../packages/phone-client/results";
import { PhoneForms } from "../../../packages/phone-client/forms";
import type { PhoneSessionSummary } from "../../desktop/src/phoneContract";
import type { SessionEvent } from "../../desktop/src/generated/SessionEvent";
import { Conversation } from "../src/ui/Conversation";
import { MessageAttachments, RecordedImages, WholeOutput, type RecordedScope } from "../src/ui/RecordedMedia";
import { Language, useText } from "../src/ui/strings";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });
const image = { type: "stored" as const, imageId: "image", mimeType: "image/png", byteLen: 8 };
const picture = { imageId: "image", mimeType: "image/png", byteLen: 8, dataBase64: "iVBORw0KGgo=" };
// The bytes are just a header: headless tests do not exercise native decoding.
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>((done) => { resolve = done; }); return { promise, resolve }; }
function fixture() {
  let generation = 1, open = true;
  const listeners = new Set<() => void>();
  const rpc = vi.fn(async (_method: string, _params: Record<string, unknown>): Promise<unknown> => picture);
  const mock = { get generation() { return generation; }, get open() { return open; },
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    results: (sessionId: string) => {
      const bound = generation;
      return new PhoneSessionResults(sessionId, async <T,>(method: string, params: Record<string, unknown>): Promise<T> => {
        if (bound !== generation || !open) throw new Error("Scope expired");
        const result = await rpc(method, params);
        if (bound !== generation || !open) throw new Error("Scope expired");
        return result as T;
      });
    } };
  const client = mock as unknown as PhoneConnection;
  return { client, rpc, scope: { client, sessionId: "session", active: true } as RecordedScope,
    replace(connected = true) { generation += 1; open = connected; for (const listener of listeners) listener(); } };
}
async function render(node: ReactNode, strict = false) {
  if (!root) { host = document.createElement("div"); document.body.append(host); root = createRoot(host); }
  await act(async () => root!.render(<Language.Provider value="zh-Hans">{strict ? <StrictMode>{node}</StrictMode> : node}</Language.Provider>));
}
function button(label: string) { const node = [...host.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.getAttribute("aria-label") === label); if (!node) throw new Error(`Button missing: ${label}`); return node; }
async function press(label: string) { await act(async () => button(label).click()); }
function WholeLabel({ scope }: { scope: RecordedScope }) { const text = useText(); return <><span>{text.timeline.readWholeOutput}</span><WholeOutput toolCallId="tool" scope={scope} /></>; }
const READ = "查看完整输出", VIEW = "查看图片 1";

describe("native recorded media and output controls", () => {
  it("reads only on a press and displays/enlarges a session-owned data URI", async () => {
    const f = fixture(); await render(<RecordedImages images={[image]} scope={f.scope} />, true);
    expect(f.rpc).not.toHaveBeenCalled(); await press(VIEW);
    expect(f.rpc).toHaveBeenCalledExactlyOnceWith("session.readToolImage", { sessionId: "session", imageId: "image" });
    expect(host.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");
    await press("放大图片"); expect(host.querySelector('[role="dialog"]')).not.toBeNull(); await press("关闭图片");
    expect(host.querySelector('[role="dialog"]')).toBeNull(); expect(f.rpc).toHaveBeenCalledTimes(1);
  });
  it("shows unavailable counts/reasons without following remote URLs or inventing images", async () => {
    const f = fixture(); await render(<RecordedImages images={[{ type: "unavailable", reason: "remote_url", count: 3 }]} scope={f.scope} />);
    expect(host.textContent).toContain("3"); expect(host.textContent).toContain("远程"); expect(host.querySelector("img")).toBeNull(); expect(f.rpc).not.toHaveBeenCalled();
  });
  it.each([{ mimeType: "image/jpeg" }, { byteLen: 2, dataBase64: "aGk=" }, { imageId: "other" }])("refuses an image response that differs from its recorded metadata (%s)", async (change) => {
    const f = fixture(); f.rpc.mockResolvedValue({ ...picture, ...change }); await render(<RecordedImages images={[image]} scope={f.scope} />); await press(VIEW);
    expect(host.querySelector("img")).toBeNull(); expect(host.querySelector('[role="alert"]')).not.toBeNull();
  });
  it("clears a native decoder failure and retries only when requested", async () => {
    const f = fixture(); await render(<RecordedImages images={[image]} scope={f.scope} />); await press(VIEW);
    await act(async () => host.querySelector("img")!.dispatchEvent(new Event("error")));
    expect(host.querySelector("img")).toBeNull(); expect(f.rpc).toHaveBeenCalledTimes(1); await press("重试"); expect(f.rpc).toHaveBeenCalledTimes(2);
  });
  it("discards an in-flight image after background/replacement and closes a stale enlarged image", async () => {
    const f = fixture(), late = deferred<unknown>(); f.rpc.mockReturnValueOnce(late.promise);
    await render(<RecordedImages images={[image]} scope={f.scope} />); await press(VIEW);
    await act(async () => f.replace(false)); await act(async () => late.resolve(picture)); expect(host.querySelector("img")).toBeNull();
    await act(async () => f.replace()); await press(VIEW); await press("放大图片"); expect(host.querySelector('[role="dialog"]')).not.toBeNull();
    await act(async () => f.replace()); expect(host.querySelector('[role="dialog"]')).toBeNull(); expect(host.querySelector("img")).toBeNull(); expect(f.rpc).toHaveBeenCalledTimes(2);
  });
  it("shows old non-image attachment names and loads recorded sent pictures by id", async () => {
    const f = fixture(); await render(<MessageAttachments scope={f.scope} attachments={[{ name: "notes.txt", mediaType: "text/plain", sizeBytes: 12 }, { name: "sent.png", mediaType: "image/png", sizeBytes: 8, image }]} />);
    expect(host.textContent).toContain("notes.txt"); expect(f.rpc).not.toHaveBeenCalled(); await press("查看 sent.png");
    expect(f.rpc).toHaveBeenCalledExactlyOnceWith("session.readToolImage", { sessionId: "session", imageId: "image" });
  });
  it("does not reuse a picture or output cursor when another conversation has the same recorded id", async () => {
    const f = fixture(); await render(<RecordedImages images={[image]} scope={f.scope} />); await press(VIEW);
    await render(<RecordedImages images={[image]} scope={{ ...f.scope, sessionId: "other" }} />); expect(host.querySelector("img")).toBeNull(); await press(VIEW);
    expect(f.rpc.mock.calls.at(-1)?.[1]).toEqual({ sessionId: "other", imageId: "image" });
    f.rpc.mockResolvedValue({ text: "page", nextOffset: 4, end: false }); await render(<WholeOutput toolCallId="same" scope={f.scope} />); await press(READ);
    await render(<WholeOutput toolCallId="same" scope={{ ...f.scope, sessionId: "other" }} />); expect(host.textContent).not.toContain("page"); await press(READ);
    expect(f.rpc.mock.calls.at(-1)?.[1]).toEqual({ sessionId: "other", toolCallId: "same", offset: 0 });
  });
  it("reads one page per press, preserves Unicode byte cursors, and keeps partial text after a failed page", async () => {
    const f = fixture(); f.rpc.mockResolvedValueOnce({ text: "你好", nextOffset: 6, end: false }).mockRejectedValueOnce(new Error("Output unavailable")).mockResolvedValueOnce({ text: "!", nextOffset: 7, end: true });
    await render(<WholeLabel scope={f.scope} />); expect(f.rpc).not.toHaveBeenCalled(); await press(READ);
    expect(host.textContent).toContain("你好"); expect(host.textContent).toContain("还有输出未读取"); expect(f.rpc).toHaveBeenCalledTimes(1); await press("继续读取");
    expect(host.textContent).toContain("你好"); expect(host.textContent).toContain("Output unavailable"); await press("重试读取");
    expect(f.rpc.mock.calls.map(([, params]) => params.offset)).toEqual([0, 6, 6]); expect(host.textContent).toContain("你好!"); expect(host.textContent).not.toContain("还有输出未读取");
  });
  it("coalesces rapid presses and discards a late page when the view is closed", async () => {
    const f = fixture(), late = deferred<unknown>(); f.rpc.mockReturnValueOnce(late.promise); await render(<WholeLabel scope={f.scope} />);
    await act(async () => { button(READ).click(); button(READ).click(); }); expect(f.rpc).toHaveBeenCalledTimes(1);
    await render(<span>Closed</span>); await act(async () => late.resolve({ text: "stale text", nextOffset: 10, end: true })); expect(host.textContent).toBe("Closed");
  });
  it("starts at byte zero after a service change and cannot append a previous generation's late page", async () => {
    const f = fixture(), late = deferred<unknown>(); f.rpc.mockResolvedValueOnce({ text: "old", nextOffset: 3, end: false }).mockReturnValueOnce(late.promise).mockResolvedValueOnce({ text: "new", nextOffset: 3, end: true });
    await render(<WholeLabel scope={f.scope} />); await press(READ); await press("继续读取"); await act(async () => f.replace());
    await act(async () => late.resolve({ text: "obsolete", nextOffset: 11, end: true })); expect(host.textContent).not.toContain("old"); expect(host.textContent).not.toContain("obsolete");
    await press(READ); expect(f.rpc.mock.calls.map(([, params]) => params.offset)).toEqual([0, 3, 0]); expect(host.textContent).toContain("new");
  });
  it("shows empty completed output explicitly and rejects a page that cannot advance", async () => {
    const f = fixture(); f.rpc.mockResolvedValueOnce({ text: "", nextOffset: 0, end: true }); await render(<WholeOutput toolCallId="empty" scope={f.scope} />); await press(READ);
    expect(host.textContent).toContain("输出为空"); expect(host.querySelector("button")).toBeNull();
    f.rpc.mockResolvedValueOnce({ text: "", nextOffset: 0, end: false }); await render(<WholeOutput toolCallId="invalid" scope={f.scope} />); await press(READ);
    expect(host.textContent).not.toContain("输出为空"); expect(host.querySelector('[role="alert"]')).not.toBeNull();
  });
  it("does not call a partial empty page a completed empty output", async () => {
    const f = fixture(); f.rpc.mockResolvedValueOnce({ text: "", nextOffset: 2, end: false }).mockResolvedValueOnce({ text: "tail", nextOffset: 6, end: true });
    await render(<WholeOutput toolCallId="partial" scope={f.scope} />); await press(READ);
    expect(host.textContent).not.toContain("输出为空"); expect(host.textContent).toContain("还有输出未读取"); await press("继续读取");
    expect(f.rpc.mock.calls.map(([, params]) => params.offset)).toEqual([0, 2]); expect(host.textContent).toContain("tail");
  });
  it.each(["a".repeat(1024 * 1024 + 1), "界".repeat(350000)])("bounds actual display bytes even when a page reports an implausibly short cursor", async (text) => {
    const f = fixture(); f.rpc.mockResolvedValue({ text, nextOffset: 1, end: true });
    await render(<WholeOutput toolCallId="huge" scope={f.scope} />); await press(READ);
    expect(host.textContent).toContain("手机显示上限"); expect(host.querySelector("button")).toBeNull(); expect(host.textContent!.length).toBeLessThan(1000);
  });
  it("disables reads while disconnected without pretending an error is an empty output", async () => {
    const f = fixture(); await render(<WholeOutput toolCallId="tool" scope={{ ...f.scope, active: false }} />);
    expect(button(READ).disabled).toBe(true); await press(READ); expect(f.rpc).not.toHaveBeenCalled(); expect(host.textContent).not.toContain("输出为空");
  });
  it("binds transcript tools to their original session and offers extra output only for completed Muse MSP commands", async () => {
    const f = fixture(); const session: PhoneSessionSummary = { sessionId: "session", title: "Chat", workspaceRoot: "project", workspacePath: "/project", agent: "muse", transport: "msp", favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "ready", live: true, pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, steer: { available: false }, cancel: { available: false } } };
    const events: SessionEvent[] = [
      { sessionId: "session", seq: 1, turnId: "turn", event: { type: "turn_started", prompt: "Read fixture", attachments: [] } },
      { sessionId: "session", seq: 2, turnId: "turn", event: { type: "tool_call", tool_call_id: "muse-7", title: "Read lines", status: "completed", detail: { type: "command", command: "read fixture", output: { text: "preview", omittedBytes: 42 } } } },
    ];
    Object.assign(f.client, { watch: async () => ({ heads: { session: 2 } }), unwatch: async () => ({}), subscribeEvents: () => () => {}, rpc: async (method: string) => method === "session.inspect" ? { session, snapshot: {}, live: true } : { events, hasMore: false } });
    const forms = new PhoneForms(); f.rpc.mockResolvedValue({ text: "full fixture", nextOffset: 12, end: true });
    await render(<Conversation client={f.client} active forms={forms} session={session} />); await act(async () => [...host.querySelectorAll("button")].find((item) => item.getAttribute("aria-label")?.startsWith("read fixture"))!.click());
    expect(host.textContent).toContain("preview"); await press(READ);
    // The conversation also asks once for its start choices (StartChoices.tsx); the output is read once, on the press.
    expect(f.rpc.mock.calls.filter(([method]) => method === "session.readToolOutput")).toEqual([["session.readToolOutput", { sessionId: "session", toolCallId: "muse-7", offset: 0 }]]);
    await render(<Conversation client={f.client} active forms={forms} session={{ ...session, agent: "codex", transport: "native" }} />); expect(host.querySelector(`[aria-label="${READ}"]`)).toBeNull();
  });
});
