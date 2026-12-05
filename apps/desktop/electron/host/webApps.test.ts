import { beforeEach, describe, expect, it, vi } from "vitest";

const runtime = vi.hoisted(() => ({ views: [] as any[], profiles: new Map<string, any>(), windows: [] as any[] }));
vi.mock("electron", async () => {
  const { EventEmitter } = await import("node:events");
  class Contents extends EventEmitter {
    url = "";
    destroyed = false;
    loadURL = vi.fn(async (url: string) => { this.url = url; });
    getURL = () => this.url;
    getTitle = () => "Vendor";
    isLoading = () => false;
    isDestroyed = () => this.destroyed;
    reload = vi.fn();
    navigationHistory = { canGoBack: vi.fn(() => true), canGoForward: vi.fn(() => false), goBack: vi.fn(), goForward: vi.fn() };
    setWindowOpenHandler = vi.fn();
    close = vi.fn(() => { this.destroyed = true; });
  }
  class View {
    webContents = new Contents();
    setBounds = vi.fn();
    setVisible = vi.fn();
    constructor(public options: any) { runtime.views.push(this); }
  }
  class Popup extends EventEmitter {
    webContents = new Contents();
    destroyed = false;
    isDestroyed = () => this.destroyed;
    destroy = vi.fn(() => { this.destroyed = true; this.emit("closed"); });
    constructor() { super(); runtime.windows.push(this); }
  }
  return {
    BrowserWindow: Popup,
    WebContentsView: View,
    session: { fromPartition: (id: string) => {
      if (!runtime.profiles.has(id)) runtime.profiles.set(id, { id, setPermissionRequestHandler: vi.fn(), setPermissionCheckHandler: vi.fn() });
      return runtime.profiles.get(id);
    } },
  };
});

import { WEB_APP_URLS, WebApps, webAppId } from "./webApps";
import { WEB_APPS } from "../../src/webAppCatalog";

const RECT = { x: 800, y: 60, width: 440, height: 600 };

function setup() {
  const window = { isDestroyed: () => false, getContentSize: () => [1280, 800], contentView: { addChildView: vi.fn(), removeChildView: vi.fn() } };
  const host = { workbench: () => window as any, send: vi.fn(), shortcut: vi.fn(), openExternal: vi.fn() };
  return { apps: new WebApps(host), host, window };
}

beforeEach(() => { runtime.views.length = 0; runtime.profiles.clear(); runtime.windows.length = 0; });

describe("the web apps in the panel", () => {
  // A new tab's bookmark of a vendor's own address opens its app:
  // the page reads that address from its catalog, the host starts the app there.
  it("starts each app where the new tab's bookmarks say it is", () => {
    expect(Object.fromEntries(WEB_APPS.map((app) => [app.id, app.url]))).toEqual(WEB_APP_URLS);
  });

  it("opens an app where the panel puts it, on the vendor's own lasting profile, with nothing of Synchord's in the page", () => {
    const { apps, window } = setup();
    const state = apps.setBounds("claude", RECT);
    const view = runtime.views[0];
    expect(window.contentView.addChildView).toHaveBeenCalledWith(view);
    expect(view.webContents.loadURL).toHaveBeenCalledWith(WEB_APP_URLS.claude);
    // The Chat window's profile: a login made there carries over.
    expect(view.options.webPreferences.session.id).toBe("persist:synchord-chat-claude");
    expect(view.options.webPreferences.preload).toBeUndefined();
    expect(view.options.webPreferences.nodeIntegration).toBe(false);
    expect(view.options.webPreferences.sandbox).toBe(true);
    expect(view.setBounds).toHaveBeenLastCalledWith(RECT);
    expect(view.setVisible).toHaveBeenLastCalledWith(true);
    expect(state).toMatchObject({ app: "claude", url: WEB_APP_URLS.claude, canGoBack: true });
    // Only the clipboard write the Chat window allowed.
    const profile = runtime.profiles.get("persist:synchord-chat-claude");
    const allow = profile.setPermissionCheckHandler.mock.calls[0][0];
    expect(allow(null, "clipboard-sanitized-write")).toBe(true);
    expect(allow(null, "media")).toBe(false);
  });

  it("hides an app without closing it, and keeps each vendor apart", () => {
    const { apps } = setup();
    apps.setBounds("chatgpt", RECT);
    apps.setBounds("chatgpt", null);
    expect(runtime.views[0].setVisible).toHaveBeenLastCalledWith(false);
    expect(runtime.views[0].webContents.close).not.toHaveBeenCalled();
    apps.setBounds("chatgpt", RECT);
    expect(runtime.views).toHaveLength(1);
    apps.setBounds("gemini", RECT);
    expect(runtime.views[1].options.webPreferences.session).not.toBe(runtime.views[0].options.webPreferences.session);
    expect(apps.list().map((state) => state.app)).toEqual(["chatgpt", "gemini"]);
    // Hiding one that was never opened opens nothing.
    apps.setBounds("grok", null);
    expect(runtime.views).toHaveLength(2);
  });

  it("closes an app's page and its login popups with its tab", () => {
    const { apps, window } = setup();
    apps.setBounds("gemini", RECT);
    const view = runtime.views[0];
    const open = view.webContents.setWindowOpenHandler.mock.calls[0][0];
    const allowed = open({ url: "https://accounts.google.com/signin" });
    expect(allowed.action).toBe("allow");
    expect(allowed.overrideBrowserWindowOptions.webPreferences.session).toBe(view.options.webPreferences.session);
    expect(open({ url: "file:///etc/passwd" }).action).toBe("deny");
    const popup = new (class { webContents = { setWindowOpenHandler: vi.fn(), on: vi.fn() }; isDestroyed = () => false; destroy = vi.fn(); on = vi.fn(); })();
    view.webContents.emit("did-create-window", popup);
    apps.close("gemini");
    expect(popup.destroy).toHaveBeenCalled();
    expect(window.contentView.removeChildView).toHaveBeenCalledWith(view);
    expect(view.webContents.close).toHaveBeenCalled();
    expect(apps.list()).toEqual([]);
  });

  it("keeps a page on the web", () => {
    const { apps } = setup();
    apps.setBounds("meta", RECT);
    const contents = runtime.views[0].webContents;
    for (const event of ["will-navigate", "will-redirect"]) {
      const blocked = { preventDefault: vi.fn() };
      contents.emit(event, blocked, "file:///C:/Users");
      expect(blocked.preventDefault).toHaveBeenCalled();
      const allowed = { preventDefault: vi.fn() };
      contents.emit(event, allowed, "https://www.meta.ai/c/1");
      expect(allowed.preventDefault).not.toHaveBeenCalled();
    }
  });

  it("moves back, forward and reloads, and says so", () => {
    const { apps } = setup();
    apps.setBounds("chatgpt", RECT);
    const contents = runtime.views[0].webContents;
    apps.navigate("chatgpt", "back");
    expect(contents.navigationHistory.goBack).toHaveBeenCalled();
    apps.navigate("chatgpt", "forward");
    expect(contents.navigationHistory.goForward).not.toHaveBeenCalled();
    apps.navigate("chatgpt", "reload");
    expect(contents.reload).toHaveBeenCalled();
    expect(() => apps.navigate("chatgpt", "javascript")).toThrow();
    expect(() => apps.navigate("grok", "reload")).toThrow(/not open/);
  });

  it("reports load failures, and clears them when the page loads", () => {
    const { apps, host } = setup();
    apps.setBounds("grok", RECT);
    const contents = runtime.views[0].webContents;
    contents.emit("did-fail-load", {}, -105, "ERR_NAME_NOT_RESOLVED", "https://grok.com/", true);
    expect(host.send).toHaveBeenLastCalledWith("web-app-state", expect.objectContaining({ app: "grok", error: "ERR_NAME_NOT_RESOLVED" }));
    // An aborted load is a redirect, not a failure.
    contents.emit("did-fail-load", {}, -3, "ERR_ABORTED", "https://grok.com/", true);
    contents.emit("did-finish-load");
    expect(host.send.mock.calls.at(-1)?.[1]).not.toHaveProperty("error");
  });

  it("hands the panel's shortcuts back while the page has the keyboard", () => {
    const { apps, host } = setup();
    apps.setBounds("claude", RECT);
    const contents = runtime.views[0].webContents;
    const press = (key: string, extra: Record<string, boolean> = {}) => {
      const event = { preventDefault: vi.fn() };
      contents.emit("before-input-event", event, { type: "keyDown", key, control: true, shift: true, alt: false, meta: false, ...extra });
      return event.preventDefault;
    };
    expect(press("B")).toHaveBeenCalled();
    expect(host.shortcut).toHaveBeenLastCalledWith("new-tab");
    expect(press("f")).toHaveBeenCalled();
    expect(host.shortcut).toHaveBeenLastCalledWith("full-view");
    // Everything else is the page's.
    expect(press("c")).not.toHaveBeenCalled();
    expect(press("b", { shift: false })).not.toHaveBeenCalled();
  });

  it("opens only an https page in the user's browser, and refuses an unknown app", () => {
    const { apps, host } = setup();
    apps.setBounds("claude", RECT);
    apps.openExternal("claude");
    expect(host.openExternal).toHaveBeenCalledWith(WEB_APP_URLS.claude);
    runtime.views[0].webContents.url = "http://localhost:3000/";
    apps.openExternal("claude");
    expect(host.openExternal).toHaveBeenCalledTimes(1);
    expect(() => webAppId("__proto__")).toThrow();
    expect(() => apps.setBounds("bing", RECT)).toThrow();
  });
});
