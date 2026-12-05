/**
 * The AI vendors' own web apps, as tabs in the workbench's panel.
 *
 * They were a second window that hid the workbench while it was open, because
 * the Tauri host could not embed a remote page in the workbench's own window
 * without hanging. Electron can -- the embedded browser has drawn a
 * `WebContentsView` inside the workbench since the migration -- so each app is
 * now a page the panel positions like that browser's, and hides the same way:
 * a page given no rectangle is not visible, which is what keeps an approval
 * dialog from appearing behind it.
 *
 * What an earlier change guarded still holds, and this file is where:
 *
 * - **Each vendor keeps its own login.** Every app uses the persistent profile
 *   the Chat window used, `persist:synchord-chat-<app>`, so a login made there
 *   carries over and nothing is copied or correlated between vendors. That
 *   partition name is the user's logins: do not rename it.
 * - **Nothing of Synchord's runs in these pages.** No preload, no bridge, no
 *   script from this process; they are not the Agent's browser and no Agent
 *   tool reaches them.
 * - **Only the web.** http and https navigation only; a login popup opens in
 *   its own window on the same vendor's profile, at most eight per app.
 */
import { BrowserWindow, WebContentsView, session, type WebContents } from "electron";

import type { PanelShortcut, WebAppId, WebAppState } from "../../src/desktopHostContract";
import { clampBounds } from "./browserPolicy";
import { forwardPanelShortcuts } from "./panelShortcuts";
import { isWebUrl } from "./surfacePolicy";

/** Where each app starts. */
export const WEB_APP_URLS: Record<WebAppId, string> = {
  chatgpt: "https://chatgpt.com/",
  claude: "https://claude.ai/",
  gemini: "https://gemini.google.com/",
  grok: "https://grok.com/",
  meta: "https://www.meta.ai/",
};

const MAX_POPUPS = 8;

export function webAppId(value: unknown): WebAppId {
  if (typeof value !== "string" || !Object.hasOwn(WEB_APP_URLS, value)) throw new Error("Unknown web app.");
  return value as WebAppId;
}

export interface WebAppHost {
  workbench(): BrowserWindow | undefined;
  send(event: "web-app-state", payload: WebAppState): void;
  /** A panel shortcut pressed while the page had the keyboard. */
  shortcut(action: PanelShortcut): void;
  openExternal(url: string): void;
}

interface Page {
  app: WebAppId;
  view: WebContentsView;
  window: BrowserWindow;
  popups: Set<BrowserWindow>;
  error?: string;
}

export class WebApps {
  private readonly pages = new Map<WebAppId, Page>();
  private disposed = false;

  constructor(private readonly host: WebAppHost) {}

  list(): WebAppState[] {
    return [...this.pages.values()].map((page) => this.state(page));
  }

  /**
   * Shows the app over `bounds`, opening it the first time; `null` hides it
   * and keeps it, so a reply still streaming carries on in the background.
   */
  setBounds(id: unknown, bounds: unknown): WebAppState {
    const app = webAppId(id);
    let page = this.pages.get(app);
    if (bounds === null || bounds === undefined) {
      page?.view.setVisible(false);
      return page ? this.state(page) : { app, url: WEB_APP_URLS[app], title: "", loading: false, canGoBack: false, canGoForward: false };
    }
    const window = this.host.workbench();
    if (this.disposed || !window || window.isDestroyed()) throw new Error("The workbench is closing.");
    const [width, height] = window.getContentSize();
    const clamped = clampBounds(bounds, { width, height });
    if (!clamped) throw new Error("The web app's rectangle was not usable.");
    page ??= this.open(app, window);
    page.view.setBounds(clamped);
    page.view.setVisible(clamped.width > 0 && clamped.height > 0);
    return this.state(page);
  }

  navigate(id: unknown, action: unknown): WebAppState {
    const page = this.require(id);
    const contents = page.view.webContents;
    if (action === "back") { if (contents.navigationHistory.canGoBack()) contents.navigationHistory.goBack(); }
    else if (action === "forward") { if (contents.navigationHistory.canGoForward()) contents.navigationHistory.goForward(); }
    else if (action === "reload") contents.reload();
    else throw new Error("Unknown web app navigation.");
    return this.state(page);
  }

  /** The page's address, in the user's own browser. Only https leaves the app. */
  openExternal(id: unknown): void {
    const url = this.require(id).view.webContents.getURL();
    if (/^https:\/\//i.test(url)) this.host.openExternal(url);
  }

  /** The tab closed: the page goes, its login stays in the vendor's profile. */
  close(id: unknown): void {
    const page = this.pages.get(webAppId(id));
    if (page) this.destroy(page);
  }

  dispose(): void {
    this.disposed = true;
    for (const page of [...this.pages.values()]) this.destroy(page);
  }

  private require(id: unknown): Page {
    const page = this.pages.get(webAppId(id));
    if (!page) throw new Error("This web app is not open.");
    return page;
  }

  private open(app: WebAppId, window: BrowserWindow): Page {
    const profile = session.fromPartition(`persist:synchord-chat-${app}`);
    profile.setPermissionRequestHandler((_contents, permission, callback) => callback(permission === "clipboard-sanitized-write"));
    profile.setPermissionCheckHandler((_contents, permission) => permission === "clipboard-sanitized-write");
    const view = new WebContentsView({ webPreferences: {
      session: profile, sandbox: true, contextIsolation: true, nodeIntegration: false, webviewTag: false,
    } });
    const page: Page = { app, view, window, popups: new Set() };
    this.pages.set(app, page);
    window.contentView.addChildView(view);
    view.setVisible(false);
    this.protect(page, view.webContents, profile);
    const report = () => { if (this.pages.get(app) === page) this.host.send("web-app-state", this.state(page)); };
    const contents = view.webContents;
    for (const event of ["did-start-loading", "did-stop-loading", "did-navigate", "did-navigate-in-page", "page-title-updated"] as const) {
      contents.on(event as "did-start-loading", report);
    }
    contents.on("did-fail-load", (_event, code, message, _url, mainFrame) => {
      // -3 is an aborted load: a redirect or a navigation replacing this one.
      if (!mainFrame || code === -3) return;
      page.error = message;
      report();
    });
    contents.on("did-finish-load", () => { page.error = undefined; report(); });
    forwardPanelShortcuts(contents, (action) => this.host.shortcut(action));
    void contents.loadURL(WEB_APP_URLS[app]).catch(() => { /* did-fail-load reports it. */ });
    return page;
  }

  private protect(page: Page, contents: WebContents, profile: Electron.Session): void {
    const navigate = (event: Electron.Event, url: string) => { if (!isWebUrl(url)) event.preventDefault(); };
    contents.on("will-navigate", navigate);
    contents.on("will-redirect", navigate);
    contents.setWindowOpenHandler(({ url }) => {
      if (!isWebUrl(url) || this.disposed || page.popups.size >= MAX_POPUPS) return { action: "deny" };
      return { action: "allow", overrideBrowserWindowOptions: {
        autoHideMenuBar: true,
        webPreferences: { session: profile, sandbox: true, contextIsolation: true, nodeIntegration: false, webviewTag: false },
      } };
    });
    contents.on("did-create-window", (child) => {
      page.popups.add(child);
      this.protect(page, child.webContents, profile);
      child.on("closed", () => page.popups.delete(child));
    });
  }

  private destroy(page: Page): void {
    this.pages.delete(page.app);
    for (const popup of page.popups) if (!popup.isDestroyed()) popup.destroy();
    page.popups.clear();
    if (!page.window.isDestroyed()) page.window.contentView.removeChildView(page.view);
    if (!page.view.webContents.isDestroyed()) page.view.webContents.close({ waitForBeforeUnload: false });
  }

  private state(page: Page): WebAppState {
    const contents = page.view.webContents;
    if (contents.isDestroyed()) return { app: page.app, url: WEB_APP_URLS[page.app], title: "", loading: false, canGoBack: false, canGoForward: false };
    return {
      app: page.app,
      url: contents.getURL() || WEB_APP_URLS[page.app],
      title: contents.getTitle(),
      loading: contents.isLoading(),
      canGoBack: contents.navigationHistory.canGoBack(),
      canGoForward: contents.navigationHistory.canGoForward(),
      ...(page.error ? { error: page.error } : {}),
    };
  }
}
