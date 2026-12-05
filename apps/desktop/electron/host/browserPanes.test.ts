import { beforeEach, describe, expect, it, vi } from "vitest";

const runtime = vi.hoisted(() => ({ views: [] as any[] }));
vi.mock("electron", async () => {
  const { EventEmitter } = await import("node:events");
  class Contents extends EventEmitter {
    url = "";
    session = Object.assign(new EventEmitter(), { setPermissionRequestHandler: vi.fn(), setPermissionCheckHandler: vi.fn() });
    loadURL = vi.fn(async (url: string) => { this.url = url; });
    isDestroyed = () => false;
    getURL = () => this.url;
    getTitle = () => "Test page";
    isLoading = () => false;
    navigationHistory = { canGoBack: () => false };
    setWindowOpenHandler = vi.fn();
    setBackgroundThrottling = vi.fn();
    executeJavaScriptInIsolatedWorld = vi.fn();
    capturePage = vi.fn();
    close = vi.fn();
    stop = vi.fn();
  }
  class View {
    webContents = new Contents();
    setVisible = vi.fn();
    setBounds = vi.fn();
    constructor() { runtime.views.push(this); }
  }
  return { WebContentsView: View, session: { fromPartition: () => ({ setPermissionRequestHandler: vi.fn(), setPermissionCheckHandler: vi.fn() }) } };
});

import { BrowserPanes } from "./browserPanes";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}
const snapshot = { elements: [{ index: 0, selector: "input", tag: "input", role: "input", name: "Name", editable: true, bounds: { x: 1, y: 1, width: 30, height: 20 } }], omitted: 0, viewport: { width: 500, height: 300 } };
const located = { found: true, matches: true, visible: true, covered: false, point: { x: 10, y: 10 } };

function setup() {
  const window = {
    contentView: { addChildView: vi.fn(), removeChildView: vi.fn() },
    isDestroyed: () => false, getContentSize: () => [900, 700],
    isVisible: vi.fn(() => true), isMinimized: vi.fn(() => false),
  };
  const shortcut = vi.fn();
  const manager = new BrowserPanes({ workbench: () => window as any, send: () => true, shortcut });
  const page = manager.open("session-a", "http://localhost:1420");
  const contents = runtime.views[0].webContents;
  return { manager, page, contents, window, shortcut };
}

beforeEach(() => { runtime.views.length = 0; });

describe("browser ownership across asynchronous work", () => {
  for (const action of ["click", "type"] as const) {
    for (const interrupt of ["stop", "takeover"] as const) {
      it(`does not ${action} after ${interrupt} while locating the target`, async () => {
        const { manager, page, contents } = setup();
        contents.executeJavaScriptInIsolatedWorld.mockResolvedValueOnce(snapshot);
        const inspected = await manager.inspect(page.browserId);
        const pending = deferred<unknown>();
        contents.executeJavaScriptInIsolatedWorld.mockReturnValueOnce(pending.promise).mockResolvedValue({ found: true });
        const work = action === "click"
          ? manager.click(page.browserId, inspected.elements[0].ref)
          : manager.type(page.browserId, inspected.elements[0].ref, "value");
        const rejected = expect(work).rejects.toMatchObject({ reason: interrupt === "stop" ? "staleReference" : "controlHeldByUser" });
        if (interrupt === "stop") manager.stop(page.browserId); else manager.setOwner(page.browserId, "user");
        pending.resolve(located);
        await rejected;
        // Snapshot and target lookup ran; no mutation was dispatched.
        expect(contents.executeJavaScriptInIsolatedWorld).toHaveBeenCalledTimes(2);
      });
    }
  }

  it("does not give an old inspection fresh references after navigation", async () => {
    const { manager, page, contents } = setup();
    const pending = deferred<unknown>();
    contents.executeJavaScriptInIsolatedWorld.mockReturnValueOnce(pending.promise);
    const work = manager.inspect(page.browserId);
    const rejected = expect(work).rejects.toMatchObject({ reason: "staleReference" });
    await manager.navigate(page.browserId, "http://localhost:1420/other");
    pending.resolve(snapshot);
    await rejected;
  });

  it("reuses a conversation's page instead of exhausting the pane limit on remount", () => {
    const { manager, page } = setup();
    for (let index = 0; index < 8; index += 1) {
      expect(manager.open("session-a", `http://localhost:1420/${index}`).browserId).toBe(page.browserId);
    }
    expect(runtime.views).toHaveLength(1);
  });

  for (const unavailable of ["hidden window", "minimized window", "hidden pane"] as const) {
    it(`explains an unavailable screenshot immediately for a ${unavailable}`, async () => {
      const { manager, page, contents, window } = setup();
      manager.setBounds(page.browserId, { x: 0, y: 0, width: 800, height: 500 });
      if (unavailable === "hidden window") window.isVisible.mockReturnValue(false);
      if (unavailable === "minimized window") window.isMinimized.mockReturnValue(true);
      if (unavailable === "hidden pane") manager.setBounds(page.browserId, null);
      await expect(manager.screenshot(page.browserId)).rejects.toThrow("Show the browser pane");
      expect(contents.capturePage).not.toHaveBeenCalled();
    });
  }

  it("does not label an old screenshot with the page reached during capture", async () => {
    const { manager, page, contents } = setup();
    manager.setBounds(page.browserId, { x: 0, y: 0, width: 800, height: 500 });
    const pending = deferred<unknown>();
    contents.capturePage.mockReturnValueOnce(pending.promise);
    const work = manager.screenshot(page.browserId);
    const rejected = expect(work).rejects.toMatchObject({ reason: "staleReference" });
    await manager.navigate(page.browserId, "http://localhost:1420/other");
    pending.resolve({ isEmpty: () => false, toPNG: () => Buffer.alloc(24) });
    await rejected;
  });
});

describe("the panel's keys on a page it draws", () => {
  it("hands the panel's two chords back and leaves every other key to the page", () => {
    const { contents, shortcut } = setup();
    const press = (key: string, extra: Record<string, boolean> = {}) => {
      const event = { preventDefault: vi.fn() };
      contents.emit("before-input-event", event, { type: "keyDown", key, control: true, shift: true, alt: false, meta: false, ...extra });
      return event.preventDefault;
    };
    expect(press("F")).toHaveBeenCalled();
    expect(shortcut).toHaveBeenLastCalledWith("full-view");
    expect(press("b", { control: false, meta: true })).toHaveBeenCalled();
    expect(shortcut).toHaveBeenLastCalledWith("new-tab");
    // The page's own: a find, a chord with Alt, a key released.
    expect(press("f", { shift: false })).not.toHaveBeenCalled();
    expect(press("f", { alt: true })).not.toHaveBeenCalled();
    const released = { preventDefault: vi.fn() };
    contents.emit("before-input-event", released, { type: "keyUp", key: "f", control: true, shift: true, alt: false, meta: false });
    expect(released.preventDefault).not.toHaveBeenCalled();
    expect(shortcut).toHaveBeenCalledTimes(2);
  });
});

describe("a page the user lent to a conversation", () => {
  async function lend() {
    const { manager, contents: own, window } = setup();
    const { WebContentsView } = await import("electron");
    const view = new (WebContentsView as any)({});
    const lentContents = view.webContents;
    lentContents.url = "https://example.com/issues/1";
    lentContents.removeListener = vi.fn(lentContents.removeListener.bind(lentContents));
    let bounds: { x: number; y: number; width: number; height: number } | undefined = { x: 0, y: 0, width: 800, height: 500 };
    const state = manager.share("session-a", { page: "page-1", view, bounds: () => bounds });
    return { manager, own, window, view, lentContents, state, hide: () => { bounds = undefined; } };
  }

  it("takes the place of the conversation's own page, on the lent page's site", async () => {
    const { manager, own, window, view, lentContents, state } = await lend();
    expect(state.shared).toEqual({ page: "page-1", origin: "https://example.com", suspended: false });
    // The Agent's own page gave way to it.
    expect(own.close).toHaveBeenCalled();
    expect(manager.list().map((page) => page.browserId)).toEqual([state.browserId]);
    expect(lentContents.setBackgroundThrottling).toHaveBeenCalledWith(false);
    // Its tab places it; the Browser panel does not.
    manager.setBounds(state.browserId, { x: 1, y: 1, width: 300, height: 300 });
    expect(view.setBounds).not.toHaveBeenCalled();
    lentContents.executeJavaScriptInIsolatedWorld.mockResolvedValueOnce(snapshot);
    await manager.inspect(state.browserId);
    expect(lentContents.executeJavaScriptInIsolatedWorld).toHaveBeenCalled();
    // Within its site it may go on; anywhere else is refused.
    manager.open("session-a", "https://example.com/issues/2");
    expect(lentContents.loadURL).toHaveBeenLastCalledWith("https://example.com/issues/2");
    let refused: unknown;
    try { manager.open("session-a", "https://other.example.org/"); } catch (error) { refused = error; }
    expect(refused).toMatchObject({ reason: "blockedTarget" });
    await expect(manager.navigate(state.browserId, "https://other.example.org/")).rejects.toMatchObject({ reason: "blockedTarget" });
    expect(window.contentView.removeChildView).toHaveBeenCalledTimes(1);
  });

  it("stops the Agent when the page leaves its site, until it is lent again", async () => {
    const { manager, lentContents, state } = await lend();
    lentContents.url = "https://other.example.org/";
    lentContents.emit("did-navigate", {}, "https://other.example.org/");
    expect(manager.list()[0].shared?.suspended).toBe(true);
    await expect(manager.inspect(state.browserId)).rejects.toMatchObject({ reason: "blockedTarget" });
  });

  it("gives the page back untouched, and cannot photograph it while its tab is hidden", async () => {
    const { manager, window, view, lentContents, state, hide } = await lend();
    hide();
    await expect(manager.screenshot(state.browserId)).rejects.toThrow(/lent page's tab/);
    manager.unshare("page-1");
    expect(manager.list()).toEqual([]);
    expect(lentContents.close).not.toHaveBeenCalled();
    expect(window.contentView.removeChildView).not.toHaveBeenCalledWith(view);
    expect(lentContents.setBackgroundThrottling).toHaveBeenLastCalledWith(true);
    expect(lentContents.removeListener).toHaveBeenCalledWith("did-navigate", expect.any(Function));
  });

  // The Agent's own page refuses every download (`protect`), and the tool
  // tells Agents it has none. A lent page is the person's tab: its profile
  // saves whatever it downloads into their Downloads folder without a dialog
  // (webDownloads.ts), and a click the Agent sends is a click on that page.
  it("refuses a download the lent page starts while the Agent has it", async () => {
    const { own, lentContents } = await lend();
    // As the Agent's own page does.
    const refused = { preventDefault: vi.fn() };
    own.session.emit("will-download", refused, { getURL: () => "https://example.com/files/setup.exe" }, own);
    expect(refused.preventDefault).toHaveBeenCalled();
    const event = { preventDefault: vi.fn() };
    lentContents.session.emit("will-download", event, { getURL: () => "https://example.com/files/setup.exe" }, lentContents);
    expect(event.preventDefault).toHaveBeenCalled();
  });
});
