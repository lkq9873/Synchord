import { describe, expect, it, vi } from "vitest";

// The worker as it is served: a plain script, run here in a stand-in for its scope.
const sources = import.meta.glob("../../phone/public/sw.js", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const source = Object.values(sources)[0];

const ORIGIN = "https://pc.tail1234.ts.net";
type Listener = (event: { waitUntil(work: Promise<unknown>): void } & Record<string, unknown>) => void;

/** The page's IndexedDB as the worker reads it: one store, with the language chosen on the phone. */
function storage(chosen?: string) {
  const later = (request: Record<string, unknown>, result?: unknown) => {
    setTimeout(() => { request.result = result; (request.onsuccess as () => void)?.(); });
    return request;
  };
  const database = { close: vi.fn(), transaction: () => ({ objectStore: () => ({ get: (key: string) => later({}, key === "language" ? chosen : undefined) }) }) };
  return { open: () => later({}, database) };
}

function worker(language = "en-US", indexedDB?: unknown) {
  const listeners = new Map<string, Listener>();
  const shown: Array<{ title: string; options: { body: string; tag: string; icon: string; data: { url: string; eventId?: string } } }> = [];
  const notifications: Array<{ tag: string; close: ReturnType<typeof vi.fn> }> = [];
  const windows: Array<{ url: string; focus: ReturnType<typeof vi.fn>; postMessage: ReturnType<typeof vi.fn> }> = [];
  const openWindow = vi.fn(async (_url: string) => undefined);
  const scope = {
    registration: {
      scope: `${ORIGIN}/phone/`,
      showNotification: async (title: string, options: (typeof shown)[number]["options"]) => { shown.push({ title, options }); },
      getNotifications: async () => notifications,
    },
    location: { origin: ORIGIN },
    navigator: { language },
    indexedDB,
    clients: { matchAll: async () => windows, openWindow, claim: async () => undefined },
    addEventListener: (type: string, listener: Listener) => listeners.set(type, listener),
    skipWaiting: async () => undefined,
  };
  new Function("self", "caches", source)(scope, { open: async () => ({ addAll: async () => undefined }), keys: async () => [] });
  /** Runs one event to the end of whatever it asked to be waited for. */
  const dispatch = async (type: string, event: Record<string, unknown>) => {
    const waits: Promise<unknown>[] = [];
    listeners.get(type)!({ ...event, waitUntil: (work) => { waits.push(work); } });
    await Promise.all(waits);
  };
  const push = (payload: unknown) => dispatch("push", { data: payload === undefined ? null : { json: () => { if (payload === "garbled") throw new Error("not JSON"); return payload; } } });
  return { dispatch, push, shown, notifications, windows, openWindow };
}

const payload = (overrides: Record<string, unknown> = {}) => ({
  version: 1, eventId: "e1", kind: "approval", sessionId: "s1", requestId: "r1", title: "Synchord", body: "A conversation needs approval.",
  url: "/phone/#session=s1", tag: "synchord:approval:r1", sentAtUnixMs: 1, ...overrides,
});

describe("the phone's service worker", () => {
  it("is the script the page registers", () => {
    expect(Object.keys(sources)).toHaveLength(1);
    expect(source).toContain('addEventListener("push"');
  });

  it("shows each push with its tag and the conversation it opens", async () => {
    const sw = worker();
    await sw.push(payload());
    expect(sw.shown).toEqual([{ title: "Synchord", options: {
      body: "A conversation needs approval.", tag: "synchord:approval:r1", icon: "/phone/icons/icon-192.png", data: { url: "/phone/#session=s1", eventId: "e1" },
    } }]);
  });

  it("says it in the phone's language, by the kind the computer names", async () => {
    const chinese = worker("zh-CN");
    await chinese.push(payload());
    await chinese.push(payload({ kind: "input", body: "A conversation needs your answer.", tag: "synchord:input:r2" }));
    await chinese.push(payload({ kind: "turn_completed", body: "A conversation turn has finished.", tag: "synchord:turn_completed:t1" }));
    expect(chinese.shown.map((item) => item.options.body)).toEqual(["有对话在等你批准。", "有对话在等你回答。", "有一轮对话结束了。"]);
    // A kind this page does not know yet keeps the computer's own words.
    await chinese.push(payload({ kind: "review_ready", body: "A review is ready." }));
    await chinese.push(payload({ kind: "constructor", body: "Odd." }));
    expect(chinese.shown.slice(3).map((item) => item.options.body)).toEqual(["A review is ready.", "Odd."]);
    const japanese = worker("ja-JP");
    await japanese.push(payload());
    expect(japanese.shown[0].options.body).toBe("承認を待っている会話があります。");
  });

  it("says it in the language chosen on the phone, whatever the phone's own", async () => {
    const chosen = worker("ja-JP", storage("zh-Hans"));
    await chosen.push(payload());
    expect(chosen.shown[0].options.body).toBe("有对话在等你批准。");
    const english = worker("zh-CN", storage("en"));
    await english.push(payload());
    expect(english.shown[0].options.body).toBe("A conversation needs approval.");
    // Nothing chosen, or no storage to read: the phone's language.
    const unset = worker("ja-JP", storage(undefined));
    await unset.push(payload());
    expect(unset.shown[0].options.body).toBe("承認を待っている会話があります。");
    const broken = worker("zh-CN", { open: () => { throw new Error("blocked"); } });
    await broken.push(payload());
    expect(broken.shown[0].options.body).toBe("有对话在等你批准。");
  });

  it("still shows something for a push it cannot read, as iOS requires, and opens only its own page", async () => {
    const sw = worker("zh-CN");
    await sw.push("garbled");
    await sw.push(undefined);
    await sw.push(payload({ version: 2 }));
    await sw.push(payload({ url: "https://elsewhere.example/phone/" }));
    expect(sw.shown.map((item) => [item.title, item.options.body, item.options.tag, item.options.data.url])).toEqual([
      ["Synchord", "", "synchord", "/phone/"],
      ["Synchord", "", "synchord", "/phone/"],
      ["Synchord", "", "synchord", "/phone/"],
      ["Synchord", "有对话在等你批准。", "synchord:approval:r1", "/phone/"],
    ]);
  });

  it("brings the open page to the conversation when a notification is tapped, or opens one", async () => {
    const sw = worker();
    const close = vi.fn();
    await sw.dispatch("notificationclick", { notification: { close, data: { url: "/phone/#session=s1" } } });
    expect(close).toHaveBeenCalled();
    expect(sw.openWindow).toHaveBeenCalledWith(`${ORIGIN}/phone/#session=s1`);

    const open = { url: `${ORIGIN}/phone/#session=other`, focus: vi.fn(), postMessage: vi.fn() };
    sw.windows.push({ url: `${ORIGIN}/elsewhere`, focus: vi.fn(), postMessage: vi.fn() }, open);
    await sw.dispatch("notificationclick", { notification: { close, data: { url: "/phone/#session=s2" } } });
    expect(open.postMessage).toHaveBeenCalledWith({ type: "open", url: `${ORIGIN}/phone/#session=s2` });
    expect(open.focus).toHaveBeenCalled();
    expect(sw.openWindow).toHaveBeenCalledTimes(1);
    // An address that is not this page's is not followed.
    await sw.dispatch("notificationclick", { notification: { close, data: { url: "https://elsewhere.example/" } } });
    expect(open.postMessage).toHaveBeenLastCalledWith({ type: "open", url: `${ORIGIN}/phone/` });
  });

  it("takes down the notifications of requests the page says are settled", async () => {
    const sw = worker();
    const settled = { tag: "synchord:approval:r1", close: vi.fn() }, waiting = { tag: "synchord:input:r2", close: vi.fn() };
    sw.notifications.push(settled, waiting);
    await sw.dispatch("message", { data: { type: "dismiss", tags: ["synchord:approval:r1", "synchord:input:r1"] } });
    expect(settled.close).toHaveBeenCalled();
    expect(waiting.close).not.toHaveBeenCalled();
    await sw.dispatch("message", { data: { type: "something else" } });
    expect(waiting.close).not.toHaveBeenCalled();
  });
});
