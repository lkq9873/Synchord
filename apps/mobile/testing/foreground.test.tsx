import { act, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PhoneConnection, PhoneConnectionView } from "../../../packages/phone-client/connection";
import { PhoneActions, type PhoneActionObservation } from "../../../packages/phone-client/operations";
import { PhoneConversations } from "../../../packages/phone-client/conversations";
import type { Gateway } from "../../../packages/phone-client/gateway";
import type { PhoneAgent, PhoneState } from "../../desktop/src/phoneContract";
import { uiTextFor } from "../../desktop/src/i18n";
import { approvalOptionLabel } from "../../desktop/src/agentdText";
import { ComposerJournal, type ComposerRecord } from "../src/client/composerJournal";
import { ComposerJournalContext } from "../src/client/useComposerJournal";
import { Workbench } from "../src/ui/Workbench";
import { Language } from "../src/ui/strings";
import { selectPhoto } from "../src/client/photos";
import { ShareInbox } from "../src/client/shares";
import { PickerRecovery, type PickerCheckpoint } from "../src/client/pickerRecovery";
import { PickerRecoveryContext } from "../src/client/usePickerRecovery";
import { NativeNotificationsContext } from "../src/client/useNativeNotifications";
import { TaskShelf } from "../src/client/taskShelf";
import { TaskShelfContext } from "../src/client/useTaskShelf";
import type { NativeNotifications } from "../src/client/notifications";
import { notificationFixture, owner as notificationOwner, now as notificationNow, response as notificationResponse, event as notificationEvent } from "./notificationFixture";
vi.mock("../src/client/usePhoneConnection", () => ({ usePhoneConnection: vi.fn() }));
vi.mock("../src/client/photos", () => ({ selectPhoto: vi.fn() }));
(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); vi.mocked(selectPhoto).mockReset(); vi.restoreAllMocks(); });
const field = (id: string, label: string) => ({ id, label, description: "", kind: "text" as const, required: true, choices: [], minimum: null, maximum: null, minLength: null, maxLength: null, alternativeTo: null, minItems: null, maxItems: null });
async function fixture(shares?: ShareInbox, recovery?: PickerRecovery, journal?: ComposerJournal, notifications?: NativeNotifications, taskShelf?: TaskShelf) {
  const state: PhoneState = { revision: 1, service: { connected: true, connectionId: "service" }, pending: [], tasks: [], workflows: { revision: 1, observing: true, runs: [] },
    catalog: { projects: [{ workspaceRoot: "project", workspacePath: "/project", lastOpenedAtUnixMs: 0 }], sessions: [{ sessionId: "session", title: "Fixture chat", workspaceRoot: "project", workspacePath: "/project", agent: "antigravity", agentVersion: "fixture", transport: "antigravity_server", favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "ready", live: true, pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, steer: { available: false }, cancel: { available: false } } }] } };
  const agents: PhoneAgent[] = [{ id: "antigravity", name: "Antigravity", available: true, models: ["flash-high"], modelDetails: [{ id: "flash-high", name: "Flash", description: "Notice" }], reasoningEfforts: ["low", "high"], permissionModes: [], dangerousPermissionModes: [], launch: { model: true, reasoningEffort: true, permissionMode: false } }];
  let view: PhoneConnectionView = { status: "open", ready: true, state }, number = 0, lose = false;
  const listeners = new Set<() => void>(), changes = () => { view = { ...view, state }; for (const fn of listeners) fn(); };
  const observation: PhoneActionObservation = { foreground: true, socketOpen: true, socketGeneration: 1, stateGeneration: 1, bootstrapGeneration: 1, bootstrap: { bootId: "boot", features: ["operations", "workflows"] }, state };
  const effects = vi.fn();
  const replies = new Map<string, unknown>();
  const configOptions = [{ id: "model", name: "Model", currentValue: "flash-high", choices: [{ value: "flash-high", name: "Flash", description: "Notice" }, { value: "next", name: "New" }], changeBehavior: "live" }];
  const snapshot = { seq: 0, configOptions, acceptsImagePrompts: true };
  const rpc: Gateway["rpc"] = async <T,>(method: string, params: Record<string, unknown>, id?: string): Promise<T> => {
    if (!id) return (method === "agent.list" ? { agents } : method === "session.inspect" ? { session: state.catalog!.sessions[0], snapshot } : { events: [], hasMore: false }) as T;
    if (!replies.has(id)) {
      effects(method, JSON.parse(JSON.stringify(params)), id);
      const result = method === "turn.start" ? { turnId: "turn" } : method === "turn.cancel" ? { cancelled: true }
        : method === "approval.respond" || method === "input.respond" ? { answered: true } : method === "session.create" ? { sessionId: "session" }
          : method === "session.configure" ? { configId: params.configId, value: params.value } : { accepted: true };
      replies.set(id, result);
      if (method === "approval.respond" || method === "input.respond") state.pending = state.pending.filter((entry) => entry.requestId !== params.requestId);
      if (method === "session.configure") configOptions[0].currentValue = String(params.value);
      changes();
    }
    if (lose) { lose = false; throw new TypeError("Acknowledgement lost"); }
    return replies.get(id) as T;
  };
  const mock = { snapshot: () => view, subscribe: (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn); }; }, subscribeEvents: () => () => {}, generation: 1, open: true,
    watch: async () => ({ heads: { session: 0 } }), unwatch: async () => ({}), rpc, reconnect: vi.fn(),
    actions: new PhoneActions({ rpc }, () => observation, () => `command-${++number}`),
    conversations: new PhoneConversations({ rpc }, { rpc }, () => observation, () => 1, () => `command-${++number}`, changes),
    results: () => ({ task: async () => ({ output: { text: "Retained task result" } }) }) };
  const client = mock as unknown as PhoneConnection;
  const device = { origin: "https://fixture.tailnet.ts.net", token: "fixture-only", deviceId: "phone", name: "Fixture", serverId: "desktop", version: 1 as const, ...(notifications ? notificationOwner : {}) };
  function Screen() { const current = useSyncExternalStore(mock.subscribe, mock.snapshot); return <NativeNotificationsContext.Provider value={notifications}><Language.Provider value="zh-Hans"><ComposerJournalContext.Provider value={journal}><PickerRecoveryContext.Provider value={recovery}><TaskShelfContext.Provider value={taskShelf}><Workbench {...{ client, device, shares }} view={current} forget={async () => {}} locale="zh-Hans" setLocale={() => {}} /></TaskShelfContext.Provider></PickerRecoveryContext.Provider></ComposerJournalContext.Provider></Language.Provider></NativeNotificationsContext.Provider>; }
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Screen />));
  return { state, agents, snapshot, effects, changes, loseNext() { lose = true; }, disconnect() { view = { ...view, ready: false, status: "reconnecting" }; observation.socketOpen = false; changes(); } };
}
function button(label: string): HTMLButtonElement { const scope = host.querySelector('[role="dialog"]') ?? host; const node = [...scope.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.getAttribute("aria-label") === label || item.textContent === label); if (!node) throw new Error(`Button missing: ${label}`); return node; }
async function press(label: string) { await act(async () => button(label).click()); }
async function type(label: string, value: string) {
  const node = host.querySelector<HTMLInputElement | HTMLTextAreaElement>(`[aria-label="${label}"]`)!;
  await act(async () => { Object.getOwnPropertyDescriptor(node instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, "value")!.set!.call(node, value); node.dispatchEvent(new Event("input", { bubbles: true })); });
}
describe("layout B native foreground controls (headless fixture)", () => {
  // Inside a conversation the tab bar gives way to its composer; Back leaves it.
  const leave = () => press("返回");
  const attachment = { type: "image" as const, name: "screen.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" };
  const photo = { id: "photo", bytes: 8, attachment };
  function picker(record?: PickerCheckpoint) {
    let saved = record;
    const store = { load: vi.fn(async () => saved), save: vi.fn(async (v: PickerCheckpoint) => { saved = structuredClone(v); }), clear: vi.fn(async () => { saved = undefined; }) };
    return { store, recovery: new PickerRecovery(store, async () => undefined, () => "picker") };
  }
  const savedPicker = (): PickerCheckpoint => ({ version: 1, id: "picker", owner: { origin: "https://fixture.tailnet.ts.net", serverId: "desktop", deviceId: "phone" }, sessionId: "session", created: Date.now(), phase: "ready", draft: { prompt: "Recovered draft", photos: [photo] } });

  function composer(record?: unknown) {
    let saved = record;
    const io = { load: vi.fn(async () => saved), save: vi.fn(async (v: ComposerRecord) => { saved = structuredClone(v); }), clear: vi.fn(async () => { saved = undefined; }) };
    return { io, journal: new ComposerJournal(io), saved: () => saved as ComposerRecord };
  }
  const control = (method: string, params: Record<string, unknown>) => ({ version: 1, method, id: "original-action", encodedParams: JSON.stringify(params), owner: { bootId: "boot", connectionId: "service" }, firstSentAt: Date.now(), unknown: false });
  it("keeps an unconfigured APK's foreground controls and explains Firebase without prompting", async () => {
    const n = notificationFixture(undefined, false); await n.connect();
    try {
      const f = await fixture(undefined, undefined, undefined, n.client); await press("设置");
      expect(host.textContent).toContain("这个安装包没有配置 Firebase"); expect(button("手机通知").disabled).toBe(true); expect(n.port.requestPermission).not.toHaveBeenCalled();
      await press("对话"); await press("Fixture chat"); expect(host.querySelector('[aria-label="消息"]')).not.toBeNull(); expect(f.effects).not.toHaveBeenCalled();
    } finally { n.client.dispose(); }
  });
  it("opens a completed notification only after fresh matching state, without dispatching an action", async () => {
    vi.spyOn(Date, "now").mockReturnValue(notificationNow);
    const n = notificationFixture(); await n.connect(); await n.client.enable(); await n.client.settled();
    try {
      const f = await fixture(undefined, undefined, undefined, n.client); await act(async () => n.receive(notificationResponse()));
      expect(host.querySelector('[aria-label="消息"]')).not.toBeNull(); expect(f.effects).not.toHaveBeenCalled(); expect(n.saved()?.pending).toBeUndefined(); expect(n.saved()?.handled).toHaveLength(1);
    } finally { n.client.dispose(); }
  });
  it("focuses the notified approval in Pending and waits for a human decision", async () => {
    vi.spyOn(Date, "now").mockReturnValue(notificationNow);
    const n = notificationFixture(); await n.connect(); await n.client.enable(); await n.client.settled();
    n.gateway.nativePushEvent.mockResolvedValue({ ...notificationEvent(), kind: "approval", requestId: notificationOwner.deviceId });
    try {
      const f = await fixture(undefined, undefined, undefined, n.client);
      f.state.pending = [{ kind: "approval", requestId: notificationOwner.deviceId, request: { sessionId: "session", turnId: "turn", approvalId: "original", title: "Notified approval", options: [{ optionId: "allow", label: "Allow", kind: "allow_once" }] } }];
      await act(async () => f.changes()); await act(async () => n.receive(notificationResponse()));
      expect(host.textContent).toContain("来自通知"); expect(host.textContent).toContain("Notified approval"); expect(host.querySelector('[role="tab"][aria-label="待处理"]')?.getAttribute("aria-selected")).toBe("true");
      expect(f.effects).not.toHaveBeenCalled();
    } finally { n.client.dispose(); }
  });
  it("refuses a disappeared notification target and leaves existing conversations untouched", async () => {
    vi.spyOn(Date, "now").mockReturnValue(notificationNow);
    const n = notificationFixture(); await n.connect(); await n.client.enable(); await n.client.settled(); n.gateway.nativePushEvent.mockResolvedValue({ ...notificationEvent(), sessionId: "missing-session" });
    try {
      const f = await fixture(undefined, undefined, undefined, n.client); await act(async () => n.receive(notificationResponse()));
      expect(host.textContent).toContain("通知对应的对话或请求已经不在了"); expect(host.querySelector('[aria-label="消息"]')).toBeNull(); expect(f.effects).not.toHaveBeenCalled();
    } finally { n.client.dispose(); }
  });
  it("keeps a cold approval accessible after dismissal and retries the exact saved decision", async () => {
    const params = { requestId: "old-broker", response: { optionId: "feedback", feedback: "Original feedback" } };
    const c = composer({ version: 2, owner: savedPicker().owner, entries: [], controls: [{ key: "approval:old-broker", draft: "Original feedback", intent: control("approval.respond", params), context: { sessionId: "session", title: "Original approval", choice: "Return feedback" } }] });
    const f = await fixture(undefined, undefined, c.journal); expect(f.effects).not.toHaveBeenCalled(); await press("查看未确认操作");
    expect(host.textContent).toContain("Original approval"); expect(host.textContent).toContain("Original feedback"); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("approval.respond", params, "original-action"); expect(c.saved().controls).toEqual([]);
  });
  it("restores question drafts to their exact broker form without answering until pressed", async () => {
    const c = composer({ version: 2, owner: savedPicker().owner, entries: [], controls: [{ key: "input:question-broker", draft: { values: { reply: "Saved question words" }, clarification: "" } }] });
    const f = await fixture(undefined, undefined, c.journal); f.state.pending = [{ kind: "input", requestId: "question-broker", request: { sessionId: "session", inputId: "raw", title: "Answer the original", fields: [field("reply", "Answer")] } }];
    await act(async () => f.changes()); await press("待处理"); expect((host.querySelector('[aria-label="Answer"]') as HTMLTextAreaElement).value).toBe("Saved question words"); expect(f.effects).not.toHaveBeenCalled();
    await press(uiTextFor("zh-Hans").userInput.submit); expect(f.effects.mock.calls[0]).toEqual(["input.respond", { requestId: "question-broker", response: { action: "accept", values: { reply: "Saved question words" } } }, "command-1"]); expect(c.saved().controls).toEqual([]);
  });
  it("routes a recovered creation acknowledgement from the saved-actions panel to its original new session", async () => {
    const params = { workspacePath: "/project", agent: "antigravity" };
    const c = composer({ version: 2, owner: savedPicker().owner, entries: [], controls: [{ key: "session.create", intent: control("session.create", params) }] });
    const f = await fixture(undefined, undefined, c.journal); await press("查看未确认操作"); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("session.create", params, "original-action"); expect(host.querySelector('[aria-label="消息"]')).not.toBeNull(); expect(c.saved().controls).toEqual([]);
  });
  it("keeps an unconfirmed setting retry reachable when its option is no longer offered", async () => {
    const params = { sessionId: "session", configId: "model", value: "old-model" };
    const c = composer({ version: 2, owner: savedPicker().owner, entries: [], controls: [{ key: "config:session:model", intent: control("session.configure", params) }] });
    const f = await fixture(undefined, undefined, c.journal); await press("查看未确认操作"); expect(host.textContent).toContain("old-model"); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("session.configure", params, "original-action"); expect(c.saved().controls).toEqual([]);
  });
  /**
   * An open conversation shows what it waits for above its composer and is
   * answered there: Grok Build's browser question sat under Pending while the
   * open conversation looked stuck.
   */
  it("shows an open conversation's own approval above its composer and answers it there", async () => {
    const f = await fixture();
    f.state.pending = [{ kind: "approval", requestId: "browser", request: { sessionId: "session", turnId: "turn", approvalId: "raw", title: "Open http://127.0.0.1:8765/ in Synchord's browser",
      options: [{ optionId: "accept", label: "Allow once", kind: "allow_once" }, { optionId: "decline", label: "Deny", kind: "reject_once" }] } }];
    await act(async () => f.changes()); await press("Fixture chat");
    expect(host.querySelector('[aria-label="消息"]')).not.toBeNull();
    expect(host.textContent).toContain("Open http://127.0.0.1:8765/ in Synchord's browser");
    await press(approvalOptionLabel("zh-Hans", "Allow once"));
    expect(f.effects).toHaveBeenCalledWith("approval.respond", expect.objectContaining({ requestId: "browser" }), expect.anything());
  });
  it("blocks live approvals while unreadable durable storage still owns possible unconfirmed actions", async () => {
    const c = composer({ version: 2, owner: savedPicker().owner, entries: [], controls: [{ key: "input:bad", draft: "wrong" }] });
    const f = await fixture(undefined, undefined, c.journal); f.state.pending = [{ kind: "approval", requestId: "broker", request: { sessionId: "session", turnId: "turn", approvalId: "raw", title: "Approve?", options: [{ optionId: "allow", label: "Allow once", kind: "allow_once" }] } }];
    await act(async () => f.changes()); await press("待处理"); expect(button(approvalOptionLabel("zh-Hans", "Allow once")).disabled).toBe(true); expect(f.effects).not.toHaveBeenCalled();
    await press("设置"); await press("本机草稿"); await press("清除本机草稿和记录"); await press("清除"); await press("关闭"); await press("待处理");
    expect(button(approvalOptionLabel("zh-Hans", "Allow once")).disabled).toBe(false);
  });
  it("waits for task-message cleanup before resetting its input or enabling another send", async () => {
    const c = composer(), f = await fixture(undefined, undefined, c.journal); f.state.tasks = [{ sessionId: "session", tasks: { observing: true, liveBackground: [], items: [{ id: "child", description: "Child", ambient: false, acceptsMessages: true }] } }];
    // Not at work, it is under Completed; its row opens on a press, its message box in the opened part.
    await act(async () => f.changes()); await press("任务"); await press("已完成 1"); await press("Child"); await type("给子代理发消息", "Task cleanup");
    const save = c.io.save.getMockImplementation()!; let release!: () => void;
    c.io.save.mockImplementation(async (v) => { if (!v.controls?.length) await new Promise<void>((resolve) => { release = resolve; }); await save(v); });
    await press("发送给子代理"); expect(f.effects).toHaveBeenCalledOnce(); expect(button("发送给子代理").disabled).toBe(true); expect((host.querySelector('[aria-label="给子代理发消息"]') as HTMLTextAreaElement).value).toBe("Task cleanup");
    c.io.save.mockImplementation(save); await act(async () => release()); expect((host.querySelector('[aria-label="给子代理发消息"]') as HTMLTextAreaElement).value).toBe(""); expect(c.saved().controls).toEqual([]);
  });

  it("hydrates a native draft with photos without sending, then saves before manual Send", async () => {
    const c = composer({ version: 1, owner: savedPicker().owner, entries: [{ sessionId: "session", draft: { prompt: "Cold draft", photos: [photo] } }] });
    const f = await fixture(undefined, undefined, c.journal); await press("Fixture chat"); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("Cold draft"); expect(f.effects).not.toHaveBeenCalled();
    await press("发送"); expect(f.effects).toHaveBeenCalledOnce(); expect(c.io.save.mock.calls.some(([v]) => v.entries[0]?.intent?.id === "command-1")).toBe(true); expect(c.saved().entries).toEqual([]);
    expect(host.textContent).not.toContain("Saved drafts:");
  });

  it("waits for delayed acknowledged-send cleanup before resetting the live composer", async () => {
    const c = composer(), f = await fixture(undefined, undefined, c.journal); await press("Fixture chat"); await type("消息", "Cleanup wait");
    const save = c.io.save.getMockImplementation()!; let release!: () => void;
    c.io.save.mockImplementation(async (v) => { if (!v.entries.length) await new Promise<void>((resolve) => { release = resolve; }); await save(v); });
    await press("发送"); expect(f.effects).toHaveBeenCalledOnce(); expect(button("发送").disabled).toBe(true); expect(host.textContent).toContain("等待电脑确认");
    c.io.save.mockImplementation(save); await act(async () => release()); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe(""); expect(c.saved().entries).toEqual([]);
  });
  it("keeps a recovered send locked until its explicit original-request retry", async () => {
    const c = composer({ version: 1, owner: savedPicker().owner, entries: [{ sessionId: "session", draft: { prompt: "Unconfirmed", photos: [] }, intent: { version: 1, id: "original-id", method: "turn.start", encodedParams: JSON.stringify({ sessionId: "session", prompt: "Unconfirmed" }), owner: { bootId: "boot", connectionId: "service" }, firstSentAt: Date.now(), unknown: false } }] });
    const f = await fixture(undefined, undefined, c.journal); await press("Fixture chat"); expect(button("发送").disabled).toBe(true); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).disabled).toBe(true); expect(f.effects).not.toHaveBeenCalled();
    await press("重试原请求"); expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "Unconfirmed" }, "original-id"); expect(c.saved().entries).toEqual([]);
  });
  it("keeps storage errors visible and does not let a failed preflight send a new RPC", async () => {
    const c = composer(), f = await fixture(undefined, undefined, c.journal); await press("Fixture chat"); await type("消息", "Cannot save"); c.io.save.mockRejectedValue(new Error("Disk"));
    await press("发送"); expect(f.effects).not.toHaveBeenCalled(); expect(host.textContent).toContain("尚未保存"); expect(button("发送").disabled).toBe(true);
    c.io.save.mockImplementation(async (v) => { expect(v.entries[0]?.intent?.id ?? "command-1").toBe("command-1"); }); await press("重试原请求"); expect(f.effects.mock.calls[0][2]).toBe("command-1");
  });


  it("disables checked reset while a lost-reply attempt is still saving its original intent", async () => {
    const c = composer(), f = await fixture(undefined, undefined, c.journal); await press("Fixture chat"); await type("消息", "Unconfirmed wait"); f.loseNext();
    const save = c.io.save.getMockImplementation()!; let calls = 0, release!: () => void;
    c.io.save.mockImplementation(async (v) => { if (++calls === 2) await new Promise<void>((resolve) => { release = resolve; }); await save(v); });
    await press("发送"); expect(f.effects).toHaveBeenCalledOnce(); expect(button("已核对状态，准备新请求").disabled).toBe(true); expect(button("重试原请求").disabled).toBe(true);
    c.io.save.mockImplementation(save); await act(async () => release()); expect(button("已核对状态，准备新请求").disabled).toBe(false); expect(f.effects).toHaveBeenCalledOnce();
  });
  it("allows a checked new decision after a failed preflight without inventing a retry or sending automatically", async () => {
    const c = composer(), f = await fixture(undefined, undefined, c.journal); await press("Fixture chat"); await type("消息", "Too much to save"); c.io.save.mockRejectedValue(new Error("Storage"));
    await press("发送"); expect(button("发送").disabled).toBe(true); await press("已核对状态，准备新请求"); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).disabled).toBe(false); expect(f.effects).not.toHaveBeenCalled();
  });
  it("requires an explicit history check before clearing unreadable storage", async () => {
    const c = composer({ version: "broken" }), f = await fixture(undefined, undefined, c.journal); await press("Fixture chat"); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).disabled).toBe(true);
    await leave(); await press("设置"); await press("本机草稿"); await press("清除本机草稿和记录"); expect(c.io.clear).not.toHaveBeenCalled(); await press("清除"); expect(c.io.clear).toHaveBeenCalledOnce();
    await press("关闭"); await press("对话"); await press("Fixture chat"); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).disabled).toBe(false); expect(f.effects).not.toHaveBeenCalled();
  });
  it("presents only one review at a time when sharing and picker recovery coincide", async () => {
    const p = picker(savedPicker()); await p.recovery.initialize(); const inbox = new ShareInbox(); inbox.receive([{ value: "Another share" }]);
    const f = await fixture(inbox, p.recovery); expect(host.querySelectorAll('[role="dialog"]')).toHaveLength(1);
    expect(host.querySelector('[role="dialog"]')?.textContent).toContain("恢复图片草稿"); await press("稍后"); await press("收到的分享 (1)");
    expect(host.querySelectorAll('[role="dialog"]')).toHaveLength(1); expect(host.querySelector('[role="dialog"]')?.textContent).toContain("Another share");
    await press("稍后"); await press("检查中断的图片选择"); expect(host.querySelectorAll('[role="dialog"]')).toHaveLength(1); expect(f.effects).not.toHaveBeenCalled();
  });
  it("cannot send or import a share before an old checkpoint's ownership is known", async () => {
    const p = picker(savedPicker()), inbox = new ShareInbox(), f = await fixture(inbox, p.recovery); await press("Fixture chat");
    expect(button("发送").disabled).toBe(true); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).disabled).toBe(true);
    await act(async () => inbox.receive([{ value: "New share" }])); await press("Fixture chat"); await press("加入这条对话的草稿");
    expect(inbox.snapshot().entries).toHaveLength(1); expect(f.effects).not.toHaveBeenCalled();
    await press("稍后"); await act(async () => p.recovery.initialize()); expect(host.textContent).toContain("恢复图片草稿");
  });
  it("reviews a cold picker checkpoint and restores only its original draft before manual Send", async () => {
    const p = picker(savedPicker()); await p.recovery.initialize(); const f = await fixture(undefined, p.recovery);
    expect(host.textContent).toContain("恢复图片草稿"); expect(f.effects).not.toHaveBeenCalled();
    await press("恢复到原对话的草稿"); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("Recovered draft");
    expect(host.querySelector("img")?.getAttribute("src")).toContain("iVBORw0KGgo="); expect(p.store.clear).toHaveBeenCalledTimes(1); expect(f.effects).not.toHaveBeenCalled();
    await press("发送"); expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "Recovered draft", attachments: [attachment] }, "command-1");
  });
  it("does not retarget recovery from a different desktop", async () => {
    const p = picker({ ...savedPicker(), owner: { ...savedPicker().owner, deviceId: "another" } }); await p.recovery.initialize(); const f = await fixture(undefined, p.recovery);
    await press("恢复到原对话的草稿"); expect(host.textContent).toContain("另一份配对"); expect(f.effects).not.toHaveBeenCalled(); expect(p.store.clear).not.toHaveBeenCalled();
    await press("丢弃图片恢复记录"); expect(p.recovery.snapshot().record).toBeUndefined();
  });
  it("keeps a missing original conversation pending and never offers another target", async () => {
    const p = picker({ ...savedPicker(), sessionId: "missing-original" }); await p.recovery.initialize(); const f = await fixture(undefined, p.recovery);
    expect(button("恢复到原对话的草稿").disabled).toBe(true); expect(host.textContent).toContain("原对话暂不可用"); expect(f.effects).not.toHaveBeenCalled();
    expect(p.store.clear).not.toHaveBeenCalled();
  });
  it("checkpoints before selecting, then erases before exposing a normal photo draft", async () => {
    const p = picker(); await p.recovery.initialize(); const f = await fixture(undefined, p.recovery); await press("Fixture chat"); await type("消息", "Original draft");
    vi.mocked(selectPhoto).mockImplementation(async () => { expect(p.store.save).toHaveBeenCalledWith(expect.objectContaining({ phase: "picking", draft: { prompt: "Original draft", photos: [] } })); return photo; });
    await press("添加照片"); expect(p.store.clear).toHaveBeenCalledTimes(1); expect(p.recovery.snapshot().record).toBeUndefined(); expect(host.querySelector('img[alt="screen.png"]')).not.toBeNull(); expect(f.effects).not.toHaveBeenCalled();
  });
  it("keeps late selection for explicit review of its original session and blocks stale sending", async () => {
    const p = picker(); await p.recovery.initialize(); const f = await fixture(undefined, p.recovery); await press("Fixture chat"); await type("消息", "Original draft");
    let resolve!: (value: typeof photo) => void; vi.mocked(selectPhoto).mockReturnValue(new Promise((done) => { resolve = done; }));
    await press("添加照片"); await leave(); await press("任务"); await act(async () => resolve(photo));
    expect(host.textContent).toContain("恢复图片草稿"); await press("稍后"); await press("对话"); await press("Fixture chat"); expect(button("发送").disabled).toBe(true); expect(host.querySelector("img")).toBeNull();
    await press("检查中断的图片选择"); await press("恢复到原对话的草稿"); expect(button("发送").disabled).toBe(false); expect(f.effects).not.toHaveBeenCalled();
  });
  it("does not open the picker or unlock sending after checkpoint storage failure", async () => {
    const p = picker(); await p.recovery.initialize(); p.store.save.mockRejectedValueOnce(new Error("disk")); const f = await fixture(undefined, p.recovery);
    await press("Fixture chat"); await type("消息", "Keep this draft"); await press("添加照片"); expect(selectPhoto).not.toHaveBeenCalled();
    expect(host.textContent).toContain("无法保存或清除"); expect(f.effects).not.toHaveBeenCalled(); await press("丢弃图片恢复记录"); expect(button("发送").disabled).toBe(false);
  });
  it("requires an explicit share target, appends an existing draft and still waits for Send", async () => {
    const inbox = new ShareInbox(), f = await fixture(inbox); await press("Fixture chat"); await type("消息", "Existing");
    await act(async () => inbox.receive([{ value: "https://example.com/shared", shareType: "url", mimeType: "text/plain" }]));
    expect(host.querySelector('[role="dialog"]')).not.toBeNull(); expect(button("加入这条对话的草稿").disabled).toBe(true); expect(f.effects).not.toHaveBeenCalled();
    await press("Fixture chat"); await press("加入这条对话的草稿");
    expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("Existing\n\nhttps://example.com/shared");
    expect(host.querySelector('[role="dialog"]')).toBeNull(); expect(inbox.snapshot().entries).toHaveLength(0); expect(f.effects).not.toHaveBeenCalled();
    await press("发送"); expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "Existing\n\nhttps://example.com/shared" }, "command-1");
  });
  it("keeps a later share available across tabs and cannot stage until reconnected", async () => {
    const inbox = new ShareInbox(), f = await fixture(inbox); await act(async () => inbox.receive([{ value: "Keep locally" }]));
    await press("稍后"); await press("任务"); await press("对话"); await press("收到的分享 (1)"); await press("Fixture chat"); await act(async () => f.disconnect());
    expect(button("加入这条对话的草稿").disabled).toBe(true); expect(inbox.snapshot().entries).toHaveLength(1); expect(f.effects).not.toHaveBeenCalled();
  });
  it("does not change a submitted draft or its original retry when another share arrives", async () => {
    const inbox = new ShareInbox(), f = await fixture(inbox); await press("Fixture chat"); await type("消息", "Original"); f.loseNext(); await press("发送");
    await act(async () => inbox.receive([{ value: "New share" }])); await press("Fixture chat"); await press("加入这条对话的草稿");
    expect(host.textContent).toContain("尚未确认的发送"); expect(inbox.snapshot().entries).toHaveLength(1); await press("稍后");
    expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("Original"); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "Original" }, "command-1");
    await leave(); await press("收到的分享 (1)"); await press("加入这条对话的草稿"); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("New share"); expect(f.effects).toHaveBeenCalledTimes(1);
  });
  it("stages shared pictures without sending through a running turn's steering", async () => {
    const inbox = new ShareInbox(async () => photo), f = await fixture(inbox);
    Object.assign(f.state.catalog!.sessions[0], { activeTurnId: "active", actions: { start: { available: false }, steer: { available: true }, cancel: { available: true } } });
    await act(async () => { f.changes(); inbox.receive([{ value: "content://photos/one", shareType: "image", mimeType: "image/png" }]); });
    await press("Fixture chat"); await press("加入这条对话的草稿"); expect(button("追加指令").disabled).toBe(true); expect(host.querySelector('img[alt="screen.png"]')).not.toBeNull(); expect(f.effects).not.toHaveBeenCalled();
  });
  it("says in the person's words that the last picture selection is still closing", async () => {
    await fixture(); const busy = new Error("A picture selection is still finishing."); busy.name = "PhotoPickerBusy";
    vi.mocked(selectPhoto).mockRejectedValue(busy); await press("Fixture chat"); await press("添加照片");
    expect(host.textContent).toContain("上一次选图片还没结束，等它关掉再试。"); expect(host.textContent).not.toContain("still finishing");
  });
  it("keeps pictures with their text across tabs and sends a photo-only start once", async () => {
    const f = await fixture(); vi.mocked(selectPhoto).mockResolvedValue(photo); await press("Fixture chat"); await press("添加照片");
    expect(host.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");
    await leave(); await press("任务"); await press("对话"); await press("Fixture chat"); expect(host.querySelector('img[alt="screen.png"]')).not.toBeNull(); await press("发送");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "", attachments: [attachment] }, "command-1");
    expect(host.querySelector("img")).toBeNull();
  });
  it("locks the submitted pictures after reply loss and retries their original content/id", async () => {
    const f = await fixture(); vi.mocked(selectPhoto).mockResolvedValue(photo); await press("Fixture chat"); await type("消息", "Image prompt"); await press("添加照片"); f.loseNext(); await press("发送");
    expect(button("添加照片").disabled).toBe(true); expect(button("移除这张照片: screen.png").disabled).toBe(true);
    await leave(); await press("任务"); await press("对话"); await press("Fixture chat"); expect(host.querySelector('img[alt="screen.png"]')).not.toBeNull(); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "Image prompt", attachments: [attachment] }, "command-1"); expect(host.querySelector("img")).toBeNull();
  });
  it("retains pictures while a turn runs and never sends them through steering", async () => {
    const f = await fixture(); vi.mocked(selectPhoto).mockResolvedValue(photo); await press("Fixture chat"); await type("消息", "With image"); await press("添加照片");
    Object.assign(f.state.catalog!.sessions[0], { activeTurnId: "active", actions: { start: { available: false }, steer: { available: true }, cancel: { available: true } } });
    await act(async () => f.changes()); expect(button("追加指令").disabled).toBe(true); expect(host.textContent).toContain("随新消息发送");
    await press("移除这张照片: screen.png"); await press("追加指令"); expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.steer", { sessionId: "session", turnId: "active", prompt: "With image" }, "command-1");
  });
  it("does not lose the text on picker cancellation and cannot pick for an unsupported Agent", async () => {
    const f = await fixture(); vi.mocked(selectPhoto).mockResolvedValue(undefined); await press("Fixture chat"); await type("消息", "Keep text"); await press("添加照片");
    expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("Keep text");
    await leave(); await press("任务"); f.snapshot.acceptsImagePrompts = false; await press("对话"); await press("Fixture chat"); expect(button("添加照片").disabled).toBe(true); expect(f.effects).not.toHaveBeenCalled();
  });
  it("coalesces picker presses, disables sending during intake, and discards a late result after leaving", async () => {
    const f = await fixture(); let resolve!: (value: typeof photo) => void; vi.mocked(selectPhoto).mockReturnValue(new Promise((done) => { resolve = done; }));
    await press("Fixture chat"); await type("消息", "Draft"); await act(async () => { button("添加照片").click(); button("添加照片").click(); });
    expect(selectPhoto).toHaveBeenCalledTimes(1); expect(button("发送").disabled).toBe(true); await leave(); await press("任务"); await act(async () => resolve(photo)); await press("对话"); await press("Fixture chat");
    expect(host.querySelector("img")).toBeNull(); expect(button("发送").disabled).toBe(false); expect(f.effects).not.toHaveBeenCalled();
  });
  it("preserves a draft across tabs and submits a start once", async () => {
    const f = await fixture(); await press("Fixture chat"); await type("消息", "Keep this draft"); await leave(); await press("任务"); await press("对话"); await press("Fixture chat");
    expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("Keep this draft");
    await press("发送"); expect(f.effects).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "Keep this draft" }, "command-1");
    expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("");
  });
  it("keeps the original submitted message locked and explicitly retries a lost acknowledgement", async () => {
    const f = await fixture(); await press("Fixture chat"); await type("消息", "Original"); f.loseNext(); await press("发送");
    expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).disabled).toBe(true);
    await leave(); await press("待处理"); await press("对话"); await press("Fixture chat"); expect(button("重试原请求").disabled).toBe(false); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledTimes(1); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("");
  });
  it("retains a dismissed approval after response loss and retries its exact broker decision", async () => {
    const f = await fixture(); f.state.pending = [{ kind: "approval", requestId: "broker", request: { sessionId: "session", turnId: "turn", approvalId: "raw", title: "Run command?", options: [{ optionId: "allow", label: "Allow once", kind: "allow_once" }], detail: { subagent: "Reader", tool: { type: "command", command: "read owned fixture", cwd: "/project" } } } }];
    await act(async () => f.changes()); await press("待处理"); expect(host.textContent).toContain("read owned fixture"); expect(host.textContent).toContain("Reader");
    f.loseNext(); await press(approvalOptionLabel("zh-Hans", "Allow once")); expect(f.state.pending).toEqual([]); expect(host.textContent).toContain("Run command?");
    await press("任务"); await press("待处理"); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("approval.respond", { requestId: "broker", response: { optionId: "allow" } }, "command-1");
    expect(host.textContent).toContain("没有等你处理的请求");
  });
  it("answers a required question using its broker id and sends no invalid empty answer", async () => {
    const f = await fixture(); f.state.pending = [{ kind: "input", requestId: "question-broker", request: { sessionId: "session", inputId: "raw-input", title: "Choose", fields: [field("reply", "Answer")] } }];
    await act(async () => f.changes()); await press("待处理"); expect(button(uiTextFor("zh-Hans").userInput.submit).disabled).toBe(true); await type("Answer", "Typed answer"); await press(uiTextFor("zh-Hans").userInput.submit);
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("input.respond", { requestId: "question-broker", response: { action: "accept", values: { reply: "Typed answer" } } }, "command-1");
  });
  it("offers Grok Build's plan mode its own Chat about this and Skip interview, not a reply in words", async () => {
    const f = await fixture(); f.state.catalog!.sessions[0].agent = "grok";
    f.state.pending = [{ kind: "input", requestId: "question-broker", request: { sessionId: "session", inputId: "raw-input", title: "Which letter?", clarifies: true, fields: [field("reply", "Answer")] } }];
    const words = uiTextFor("zh-Hans").userInput;
    await act(async () => f.changes()); await press("待处理");
    expect(host.querySelector(`[aria-label="${words.explainField}"]`)).toBeNull();
    expect(host.textContent).toContain(words.skipInterview);
    await press(words.chatAboutThis);
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("input.respond", { requestId: "question-broker", response: { action: "accept", values: {}, clarification: "Chat about this" } }, "command-1");
  });
  it("shows the chosen option's preview apart from its label, as Grok Build sends its snippets", async () => {
    const f = await fixture();
    const choose = { ...field("keep", "Which snippet should stay?"), kind: "single_select" as const, choices: [
      { value: "guard", label: "Keep the guard", description: "", preview: "if items.is_empty() { return; }" },
      { value: "loop", label: "Keep the loop", description: "", preview: "for item in items { visit(item); }" }] };
    f.state.pending = [{ kind: "input", requestId: "question-broker", request: { sessionId: "session", inputId: "raw-input", title: "Which snippet should stay?", fields: [choose] } }];
    await act(async () => f.changes()); await press("待处理");
    expect(host.textContent).not.toContain("visit(item)");
    await press("Keep the loop");
    expect(host.textContent).toContain("for item in items { visit(item); }");
    expect(host.textContent).not.toContain("is_empty");
    await press(uiTextFor("zh-Hans").userInput.submit);
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("input.respond", { requestId: "question-broker", response: { action: "accept", values: { keep: "loop" } } }, "command-1");
  });
  it("omits empty model/effort defaults when creating, including a lost creation reply", async () => {
    const f = await fixture(); await press("新建对话"); expect(host.textContent).toContain("Notice"); f.loseNext(); await press("创建对话"); await leave(); await press("设置"); await press("对话");
    await press("新建对话"); await press("重试原请求");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("session.create", { workspacePath: "/project", agent: "antigravity" }, "command-1");
    expect(host.textContent).toContain("Fixture chat");
  });
  it("changes an idle conversation's model and reads its acknowledged value", async () => {
    const f = await fixture(); await press("Fixture chat"); await press("模型和推理强度"); await press("New");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("session.configure", { sessionId: "session", configId: "model", value: "next" }, "command-1");
    expect(button("New").getAttribute("aria-checked")).toBe("true");
  });
  it("messages a completed subagent and reads retained output", async () => {
    const f = await fixture(); f.state.tasks = [{ sessionId: "session", tasks: { observing: true, liveBackground: [], items: [{ id: "child", description: "Completed child", ambient: false, status: "completed", acceptsMessages: true }] } }];
    await act(async () => f.changes()); await press("任务"); await press("已完成 1"); await press("Completed child"); await type("给子代理发消息", "One follow-up"); await press("发送给子代理"); await press("读取任务输出");
    expect(f.effects).toHaveBeenCalledExactlyOnceWith("task.message", { sessionId: "session", taskId: "child", prompt: "One follow-up" }, "command-1"); expect(host.textContent).toContain("Retained task result");
  });
  it("disables sending after disconnection without throwing away the draft", async () => {
    const f = await fixture(); await press("Fixture chat"); await type("消息", "Offline draft"); await act(async () => f.disconnect());
    expect(button("发送").disabled).toBe(true); expect((host.querySelector('[aria-label="消息"]') as HTMLTextAreaElement).value).toBe("Offline draft"); expect(f.effects).not.toHaveBeenCalled();
  });
  it("steers and stops only the turn shown in the conversation", async () => {
    const f = await fixture(), session = f.state.catalog!.sessions[0];
    Object.assign(session, { activeTurnId: "observed-turn", runtime: "running", actions: { start: { available: false }, steer: { available: true }, cancel: { available: true } } });
    await act(async () => f.changes()); await press("Fixture chat"); await type("消息", "Change direction"); await press("追加指令"); await press("停止");
    expect(f.effects.mock.calls.map((call) => call.slice(0, 2))).toEqual([["turn.steer", { sessionId: "session", turnId: "observed-turn", prompt: "Change direction" }], ["turn.cancel", { sessionId: "session", turnId: "observed-turn" }]]);
  });
  it("lists the tasks at work first, then the newest, one row each", async () => {
    const f = await fixture();
    f.state.tasks = [{ sessionId: "session", tasks: { observing: true, liveBackground: [{ id: "c" }], items: [
      { id: "a", description: "Oldest", ambient: false, status: "completed", exitCode: 0, durationMs: 48000 },
      { id: "b", description: "Newer", ambient: false, status: "completed", exitCode: 1 },
      { id: "c", description: "At work", ambient: false, status: "running" },
    ] } }];
    await act(async () => f.changes()); await press("任务");
    const rows = () => [...host.querySelectorAll<HTMLElement>("[aria-label]")].map((node) => node.getAttribute("aria-label")).filter((label) => ["At work", "Newer", "Oldest"].includes(label!));
    // What finished is folded under Completed.
    expect(rows()).toEqual(["At work"]);
    await press("已完成 2");
    expect(rows()).toEqual(["At work", "Newer", "Oldest"]);
    // How each ended, on its row: how long it took, or its failing exit code.
    expect(host.textContent).toContain("48 秒"); expect(host.textContent).toContain("退出码 1");
  });
  it("stops an observed task and a workflow at the displayed revision", async () => {
    const f = await fixture();
    f.state.tasks = [{ sessionId: "session", tasks: { observing: true, liveBackground: [{ id: "child" }], items: [{ id: "child", description: "Active child", ambient: false }] } }];
    f.state.workflows = { revision: 7, observing: true, runs: [{ id: "run", name: "Fixture workflow", status: "running", updatedAtUnixMs: 0, currentStepIndex: 0, steps: [], canStop: true }] };
    await act(async () => f.changes()); await press("任务"); await press("停止任务"); await press("停止接力");
    expect(f.effects.mock.calls.map((call) => call.slice(0, 2))).toEqual([["task.stop", { sessionId: "session", taskId: "child" }], ["workflow.stop", { runId: "run", workflowRevision: 7 }]]);
  });
  it("can stop a subagent again after a message resumes the same stable task id", async () => {
    const f = await fixture(), tasks = { observing: true, liveBackground: [{ id: "child" }], items: [{ id: "child", description: "Resumable child", ambient: false, acceptsMessages: true }] };
    f.state.tasks = [{ sessionId: "session", tasks }]; await act(async () => f.changes()); await press("任务"); await press("停止任务");
    // At work its row keeps Stop in reach; stopped, its message box is a press away.
    tasks.liveBackground = []; await act(async () => f.changes()); await press("已完成 1"); await press("Resumable child"); await type("给子代理发消息", "Resume this child"); await press("发送给子代理");
    tasks.liveBackground = [{ id: "child" }]; await act(async () => f.changes()); await press("再次停止任务");
    expect(f.effects.mock.calls).toEqual([["task.stop", { sessionId: "session", taskId: "child" }, "command-1"], ["task.message", { sessionId: "session", taskId: "child", prompt: "Resume this child" }, "command-2"], ["task.stop", { sessionId: "session", taskId: "child" }, "command-3"]]);
  });
  // A pile of tasks stayed and could not be folded: now they fold and clear, as on Claude's desktop.
  it("folds what finished under Completed, clears it from this phone's list, and leaves out conversations with nothing to list", async () => {
    const io = { load: vi.fn(async () => undefined), save: vi.fn(async () => {}) }, shelf = new TaskShelf(io); await shelf.initialize();
    const f = await fixture(undefined, undefined, undefined, undefined, shelf), sessions = f.state.catalog!.sessions;
    sessions.push({ ...sessions[0], sessionId: "old", title: "Old chat", live: false }, { ...sessions[0], sessionId: "plain", title: "Plain chat" }, { ...sessions[0], sessionId: "quiet", title: "Quiet chat", live: false });
    const live = { observing: true, liveBackground: [{ id: "run" }], items: [
      { id: "done", description: "Finished build", ambient: false, status: "completed", exitCode: 0 },
      { id: "run", description: "Running check", ambient: false, status: "running" } as { id: string; description: string; ambient: boolean; status: string; exitCode?: number },
    ] };
    f.state.tasks = [{ sessionId: "session", tasks: live },
      { sessionId: "old", tasks: { observing: false, liveBackground: [], items: [{ id: "saved", description: "Saved run", ambient: false, status: "running" }] } },
      { sessionId: "plain", tasks: null }, { sessionId: "quiet", tasks: { observing: false, liveBackground: [], items: [] } }];
    await act(async () => f.changes()); await press("任务");
    // Conversations with nothing to list take no room; saved tasks keep their note.
    expect(host.textContent).not.toContain("Plain chat"); expect(host.textContent).not.toContain("Quiet chat"); expect(host.textContent).toContain("Old chat");
    expect(host.textContent).toContain("这些是保存的任务，电脑目前没在跟踪。");
    // At work on top, what finished folded under Completed.
    expect(host.textContent).toContain("Running check"); expect(host.textContent).not.toContain("Finished build"); expect(host.textContent).not.toContain("Saved run");
    await press("已完成 1"); expect(host.textContent).toContain("Finished build");
    // A group folds by its header; its arrow still opens the conversation.
    await press("Fixture chat"); expect(host.textContent).not.toContain("Running check"); expect(button("Fixture chat").getAttribute("aria-expanded")).toBe("false");
    await press("Fixture chat"); expect(host.textContent).toContain("Running check");
    // Clearing takes the finished off the list on this phone alone: nothing is sent.
    await press("清除已完成的任务");
    expect(host.textContent).not.toContain("Finished build"); expect(host.textContent).not.toContain("Old chat"); expect(host.textContent).not.toContain("已完成");
    expect(host.textContent).toContain("Running check"); expect(() => button("清除已完成的任务")).toThrow();
    expect(io.save).toHaveBeenLastCalledWith({ version: 1, cleared: { session: ["task:done"], old: ["task:saved"] }, seen: {} }); expect(f.effects).not.toHaveBeenCalled();
    // It stays cleared on the way back; what finishes next is listed.
    await press("对话"); await press("任务"); expect(host.textContent).not.toContain("Finished build");
    live.liveBackground = []; live.items[1] = { ...live.items[1], status: "completed", exitCode: 0 }; await act(async () => f.changes());
    expect(host.textContent).toContain("已完成 1"); await press("已完成 1"); expect(host.textContent).toContain("Running check"); expect(host.textContent).not.toContain("Finished build");
    await press("打开对话"); expect(host.querySelector('[aria-label="消息"]')).not.toBeNull();
  });
  it("keeps a failure the page has not shown on top for the visit, then under Completed", async () => {
    const f = await fixture(undefined, undefined, undefined, undefined, new TaskShelf());
    f.state.tasks = [{ sessionId: "session", tasks: { observing: true, liveBackground: [], items: [{ id: "child", description: "Failed child", ambient: false, kind: "subagent", status: "failed" }] } }];
    await act(async () => f.changes()); await press("任务");
    expect(host.textContent).toContain("Failed child"); expect(host.textContent).not.toContain("已完成");
    await press("对话"); await press("任务");
    expect(host.textContent).not.toContain("Failed child"); expect(host.textContent).toContain("已完成 1");
  });
  it("says there are no tasks when no conversation has any to list", async () => {
    const f = await fixture(); f.state.tasks = [{ sessionId: "session", tasks: null }, { sessionId: "other", tasks: { observing: false, liveBackground: [], items: [] } }];
    await act(async () => f.changes()); await press("任务");
    expect(host.textContent).toContain("暂无任务"); expect(host.textContent).not.toContain("这些是保存的任务");
  });
});
