import { beforeEach, describe, expect, it, vi } from "vitest";

const runtime = vi.hoisted(() => ({ views: [] as any[], profiles: new Map<string, any>() }));
vi.mock("electron", async () => {
  const { EventEmitter } = await import("node:events");
  class Contents extends EventEmitter {
    url = "";
    destroyed = false;
    loadURL = vi.fn(async (url: string) => { this.url = url; });
    getURL = () => this.url;
    getTitle = () => "Example";
    isLoading = () => false;
    isDestroyed = () => this.destroyed;
    reload = vi.fn();
    stop = vi.fn();
    navigationHistory = { canGoBack: vi.fn(() => true), canGoForward: vi.fn(() => false), goBack: vi.fn(), goForward: vi.fn() };
    setWindowOpenHandler = vi.fn();
    close = vi.fn(() => { this.destroyed = true; });
    zoomFactor = 1;
    getZoomFactor = () => this.zoomFactor;
    setZoomFactor = vi.fn((factor: number) => { this.zoomFactor = factor; });
    findInPage = vi.fn();
    stopFindInPage = vi.fn();
    focus = vi.fn();
    executeJavaScriptInIsolatedWorld = vi.fn();
  }
  class View {
    webContents = new Contents();
    setBounds = vi.fn();
    setVisible = vi.fn();
    constructor(public options: any) { runtime.views.push(this); }
  }
  return {
    BrowserWindow: class {},
    WebContentsView: View,
    session: { fromPartition: (id: string) => {
      if (!runtime.profiles.has(id)) runtime.profiles.set(id, { id, setPermissionRequestHandler: vi.fn(), setPermissionCheckHandler: vi.fn(), clearStorageData: vi.fn(async () => undefined), clearCache: vi.fn(async () => undefined) });
      return runtime.profiles.get(id);
    } },
  };
});

import { PICK_WORLD, STOP_PICK_SCRIPT, pickedElement } from "./pickElement";
import { MAX_PAGES, WEB_PAGE_PARTITION, WebPages } from "./webPages";

const RECT = { x: 800, y: 60, width: 440, height: 600 };

function setup() {
  const window = { isDestroyed: () => false, getContentSize: () => [1280, 800], contentView: { addChildView: vi.fn(), removeChildView: vi.fn() } };
  const host = { workbench: () => window as any, send: vi.fn(), opened: vi.fn(), visited: vi.fn(), retitled: vi.fn(), iconsDeclared: vi.fn(), shortcut: vi.fn(), found: vi.fn(), pageKey: vi.fn(), closed: vi.fn(), openExternal: vi.fn() };
  return { pages: new WebPages(host), host, window };
}

beforeEach(() => { runtime.views.length = 0; runtime.profiles.clear(); });

/** The panel's own web pages: any http(s) address, several at once. */
describe("the user's web pages in the panel", () => {
  it("follows a link from the workbench as a page the panel shows at once", () => {
    const { pages, host } = setup();
    pages.follow("http://localhost:5173/");
    expect(host.opened).toHaveBeenCalledWith({ page: expect.objectContaining({ page: "page-1", url: "http://localhost:5173/" }) });
    expect(runtime.views[0].webContents.loadURL).toHaveBeenCalledWith("http://localhost:5173/");
    expect(() => pages.follow("file:///etc/passwd")).toThrow();
    expect(host.opened).toHaveBeenCalledTimes(1);
  });

  it("opens a page hidden until placed, on one lasting profile, with nothing of Synchord's in it", () => {
    const { pages, window } = setup();
    const state = pages.open("https://example.com/");
    const view = runtime.views[0];
    expect(state).toMatchObject({ page: "page-1", url: "https://example.com/" });
    expect(window.contentView.addChildView).toHaveBeenCalledWith(view);
    expect(view.setVisible).toHaveBeenLastCalledWith(false);
    expect(view.webContents.loadURL).toHaveBeenCalledWith("https://example.com/");
    expect(view.options.webPreferences.session.id).toBe(WEB_PAGE_PARTITION);
    expect(WEB_PAGE_PARTITION).toBe("persist:synchord-web");
    expect(view.options.webPreferences.preload).toBeUndefined();
    expect(view.options.webPreferences.sandbox).toBe(true);
    const allow = runtime.profiles.get(WEB_PAGE_PARTITION).setPermissionCheckHandler.mock.calls[0][0];
    expect(allow(null, "clipboard-sanitized-write")).toBe(true);
    expect(allow(null, "geolocation")).toBe(false);
    pages.setBounds("page-1", RECT);
    expect(view.setBounds).toHaveBeenLastCalledWith(RECT);
    expect(view.setVisible).toHaveBeenLastCalledWith(true);
    // Every page shares the profile: a login made in one holds in the next.
    pages.open("https://example.org/");
    expect(runtime.views[1].options.webPreferences.session).toBe(view.options.webPreferences.session);
  });

  it("opens only the web, and only so many pages", () => {
    const { pages } = setup();
    for (const address of ["file:///etc/passwd", "synchord://workbench/index.html", "javascript:alert(1)", "https://user:pw@example.com/", 42]) {
      expect(() => pages.open(address)).toThrow(/Only http and https/);
    }
    for (let index = 0; index < MAX_PAGES; index += 1) pages.open(`https://example.com/${index}`);
    expect(() => pages.open("https://example.com/one-more")).toThrow(/close one first/);
  });

  it("opens a link that asks for a new tab as a tab, and a sign-in popup as a window", () => {
    const { pages, host } = setup();
    pages.open("https://example.com/");
    const open = runtime.views[0].webContents.setWindowOpenHandler.mock.calls[0][0];
    expect(open({ url: "https://example.com/docs", disposition: "foreground-tab" }).action).toBe("deny");
    expect(runtime.views).toHaveLength(2);
    expect(host.opened).toHaveBeenCalledWith({ page: expect.objectContaining({ page: "page-2", url: "https://example.com/docs" }), opener: "page-1" });
    const popup = open({ url: "https://accounts.example.com/signin", disposition: "new-window" });
    expect(popup.action).toBe("allow");
    expect(popup.overrideBrowserWindowOptions.webPreferences.session.id).toBe(WEB_PAGE_PARTITION);
    expect(open({ url: "file:///C:/Users", disposition: "foreground-tab" }).action).toBe("deny");
    expect(runtime.views).toHaveLength(2);
  });

  it("keeps a page on the web", () => {
    const { pages } = setup();
    pages.open("https://example.com/");
    const contents = runtime.views[0].webContents;
    for (const event of ["will-navigate", "will-redirect"]) {
      const blocked = { preventDefault: vi.fn() };
      contents.emit(event, blocked, "file:///C:/Users");
      expect(blocked.preventDefault).toHaveBeenCalled();
      const allowed = { preventDefault: vi.fn() };
      contents.emit(event, allowed, "http://localhost:5173/");
      expect(allowed.preventDefault).not.toHaveBeenCalled();
    }
  });

  it("goes where the address bar says, back, forward, reloads and stops", () => {
    const { pages } = setup();
    pages.open("https://example.com/");
    const contents = runtime.views[0].webContents;
    expect(pages.load("page-1", "https://example.org/")).toMatchObject({ url: "https://example.org/" });
    expect(contents.loadURL).toHaveBeenLastCalledWith("https://example.org/");
    expect(() => pages.load("page-1", "file:///etc/passwd")).toThrow();
    pages.navigate("page-1", "back");
    expect(contents.navigationHistory.goBack).toHaveBeenCalled();
    pages.navigate("page-1", "forward");
    expect(contents.navigationHistory.goForward).not.toHaveBeenCalled();
    pages.navigate("page-1", "reload");
    pages.navigate("page-1", "stop");
    expect(contents.reload).toHaveBeenCalled();
    expect(contents.stop).toHaveBeenCalled();
    expect(() => pages.navigate("page-1", "print")).toThrow();
    expect(() => pages.navigate("page-9", "reload")).toThrow(/not open/);
  });

  it("gives the history each address a page arrives at, and the title it learns", () => {
    const { pages, host } = setup();
    pages.open("https://example.com/");
    const contents = runtime.views[0].webContents;
    contents.url = "https://example.com/docs";
    contents.emit("did-navigate", {}, "https://example.com/docs", 200, "OK");
    expect(host.visited).toHaveBeenLastCalledWith("https://example.com/docs", "Example");
    contents.emit("did-navigate-in-page", {}, "https://example.com/docs#part", true);
    expect(host.visited).toHaveBeenLastCalledWith("https://example.com/docs#part", "Example");
    // A frame inside the page moving is not the page moving.
    contents.emit("did-navigate-in-page", {}, "https://ads.example.net/frame", false);
    expect(host.visited).toHaveBeenCalledTimes(2);
    contents.emit("page-title-updated", {}, "Docs", true);
    expect(host.retitled).toHaveBeenLastCalledWith("https://example.com/docs", "Docs");
    // Its icons go to the new tab's site icons.
    contents.emit("page-favicon-updated", {}, ["https://example.com/icon.png"]);
    expect(host.iconsDeclared).toHaveBeenLastCalledWith("https://example.com/docs", ["https://example.com/icon.png"]);
  });

  it("reports load failures and clears them when the page loads", () => {
    const { pages, host } = setup();
    pages.open("https://example.invalid/");
    const contents = runtime.views[0].webContents;
    contents.emit("did-fail-load", {}, -105, "ERR_NAME_NOT_RESOLVED", "https://example.invalid/", true);
    expect(host.send).toHaveBeenLastCalledWith("web-page-state", expect.objectContaining({ page: "page-1", error: "ERR_NAME_NOT_RESOLVED" }));
    contents.emit("did-fail-load", {}, -3, "ERR_ABORTED", "https://example.invalid/", true);
    contents.emit("did-finish-load");
    expect(host.send.mock.calls.at(-1)?.[1]).not.toHaveProperty("error");
  });

  it("closes a page and its popups with its tab, and hands the panel's chords back", () => {
    const { pages, host, window } = setup();
    pages.open("https://example.com/");
    const view = runtime.views[0];
    const popup = { webContents: { setWindowOpenHandler: vi.fn(), on: vi.fn() }, isDestroyed: () => false, destroy: vi.fn(), on: vi.fn() };
    view.webContents.emit("did-create-window", popup);
    const press = { preventDefault: vi.fn() };
    view.webContents.emit("before-input-event", press, { type: "keyDown", key: "B", control: true, shift: true, alt: false, meta: false });
    expect(host.shortcut).toHaveBeenCalledWith("new-tab");
    pages.close("page-1");
    expect(popup.destroy).toHaveBeenCalled();
    expect(window.contentView.removeChildView).toHaveBeenCalledWith(view);
    expect(view.webContents.close).toHaveBeenCalled();
    expect(pages.list()).toEqual([]);
  });

  it("finds in a page, zooms it in a browser's steps, and clears what the profile keeps", async () => {
    const { pages, host } = setup();
    pages.open("https://example.com/");
    const contents = runtime.views[0].webContents;
    pages.find("page-1", "pool", true, false);
    expect(contents.findInPage).toHaveBeenLastCalledWith("pool", { forward: true, findNext: false });
    pages.find("page-1", "pool", false, true);
    expect(contents.findInPage).toHaveBeenLastCalledWith("pool", { forward: false, findNext: true });
    contents.emit("found-in-page", {}, { requestId: 1, activeMatchOrdinal: 2, matches: 5, finalUpdate: true });
    expect(host.found).toHaveBeenLastCalledWith({ page: "page-1", matches: 5, active: 2 });
    pages.find("page-1", "", true, false);
    pages.stopFind("page-1");
    expect(contents.stopFindInPage).toHaveBeenCalledTimes(2);

    expect(pages.zoom("page-1", "in")).toMatchObject({ zoom: 110 });
    pages.zoom("page-1", "in");
    expect(contents.zoomFactor).toBe(1.25);
    pages.zoom("page-1", "out");
    pages.zoom("page-1", "out");
    expect(pages.zoom("page-1", "out")).toMatchObject({ zoom: 90 });
    expect(pages.zoom("page-1", "reset")).not.toHaveProperty("zoom");
    expect(() => pages.zoom("page-1", "sideways")).toThrow();

    await pages.clearData();
    const profile = runtime.profiles.get(WEB_PAGE_PARTITION);
    expect(profile.clearStorageData).toHaveBeenCalled();
    expect(profile.clearCache).toHaveBeenCalled();
  });

  it("hands Ctrl+F and Ctrl+L back as the page toolbar's, and leaves the rest to the page", () => {
    const { pages, host } = setup();
    pages.open("https://example.com/");
    const contents = runtime.views[0].webContents;
    const press = (key: string, extra: Record<string, boolean> = {}) => {
      const event = { preventDefault: vi.fn() };
      contents.emit("before-input-event", event, { type: "keyDown", key, control: true, shift: false, alt: false, meta: false, ...extra });
      return event.preventDefault;
    };
    expect(press("f")).toHaveBeenCalled();
    expect(host.pageKey).toHaveBeenLastCalledWith({ page: "page-1", key: "find" });
    expect(press("L")).toHaveBeenCalled();
    expect(host.pageKey).toHaveBeenLastCalledWith({ page: "page-1", key: "address" });
    // Ctrl+Shift+F is the panel's full view, not a search.
    press("F", { shift: true });
    expect(host.shortcut).toHaveBeenLastCalledWith("full-view");
    expect(host.pageKey).toHaveBeenCalledTimes(2);
    expect(press("c")).not.toHaveBeenCalled();
  });

  it("lends a page with where its tab draws it, and says when it closes", () => {
    const { pages, host } = setup();
    pages.open("https://example.com/");
    const lent = pages.lend("page-1");
    expect(lent.view).toBe(runtime.views[0]);
    expect(lent.bounds()).toBeUndefined();
    pages.setBounds("page-1", RECT);
    expect(lent.bounds()).toEqual(RECT);
    pages.setBounds("page-1", null);
    expect(lent.bounds()).toBeUndefined();
    expect(() => pages.lend("page-9")).toThrow(/not open/);
    pages.close("page-1");
    expect(host.closed).toHaveBeenCalledWith("page-1");
    expect(lent.bounds()).toBeUndefined();
  });

  it("lets the user point out an element, one pick at a time, and ends a pick on request", async () => {
    const { pages } = setup();
    pages.open("https://example.com/");
    const contents = runtime.views[0].webContents;
    let answer!: (value: unknown) => void;
    contents.executeJavaScriptInIsolatedWorld.mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    const picking = pages.pick("page-1");
    expect(contents.focus).toHaveBeenCalled();
    expect(contents.executeJavaScriptInIsolatedWorld.mock.calls[0][0]).toBe(PICK_WORLD);
    await expect(pages.pick("page-1")).rejects.toThrow(/already being pointed out/);
    answer({ tag: "button", role: "button", name: "Save", text: "Save", selector: "#save", url: "https://example.com/", title: "Example" });
    expect(await picking).toEqual({ tag: "button", role: "button", name: "Save", text: "Save", selector: "#save", url: "https://example.com/", title: "Example" });
    // What the script answers is checked, not trusted.
    contents.executeJavaScriptInIsolatedWorld.mockResolvedValueOnce({ tag: 7 });
    expect(await pages.pick("page-1")).toBeNull();
    contents.executeJavaScriptInIsolatedWorld.mockRejectedValueOnce(new Error("Script failed to execute"));
    expect(await pages.pick("page-1")).toBeNull();
    contents.executeJavaScriptInIsolatedWorld.mockResolvedValueOnce(undefined);
    pages.stopPick("page-1");
    expect(contents.executeJavaScriptInIsolatedWorld).toHaveBeenLastCalledWith(PICK_WORLD, [{ code: STOP_PICK_SCRIPT }]);
  });

  it("keeps only what a picked element can be described with, bounded", () => {
    expect(pickedElement(null)).toBeUndefined();
    expect(pickedElement({ tag: "div", selector: "", url: "https://example.com/" })).toBeUndefined();
    const long = pickedElement({ tag: "p", selector: "main > p", url: "https://example.com/", name: "x".repeat(500), text: "y".repeat(900), extra: "dropped" });
    expect(long?.name).toHaveLength(200);
    expect(long?.text).toHaveLength(400);
    expect(long?.role).toBe("p");
    expect(long).not.toHaveProperty("extra");
  });

  it("opens only https in the user's browser", () => {
    const { pages, host } = setup();
    pages.open("https://example.com/");
    pages.openExternal("page-1");
    expect(host.openExternal).toHaveBeenCalledWith("https://example.com/");
    pages.load("page-1", "http://localhost:3000/");
    pages.openExternal("page-1");
    expect(host.openExternal).toHaveBeenCalledTimes(1);
  });
});
