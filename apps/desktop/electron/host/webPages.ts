/**
 * The user's own web pages, as tabs in the workbench's panel (step 2 of the
 * tabbed panel): any http or https address, several at once, as the
 * browser in Codex's desktop app has them.
 *
 * They are drawn and hidden like the vendors' web apps (`webApps.ts`): a page
 * given no rectangle is not visible, which is what keeps a dialog from
 * appearing behind it. What differs:
 *
 * - **One lasting profile for all of them**, `persist:synchord-web`: a site
 *   the user signs in to stays signed in, apart from each vendor's web app
 *   and from the Agent's browser, which share nothing with it. That partition
 *   name is the user's logins: do not rename it.
 * - **A link that asks for a new tab opens one**, in the panel, beside the
 *   page that opened it; only a sized popup (a sign-in window) opens as a
 *   window, on the same profile, at most eight per page.
 *
 * As with the web apps, nothing of Synchord's runs in these pages -- no
 * preload, no bridge -- navigation stays on http and https, and no Agent tool
 * reaches them.
 */
import { BrowserWindow, WebContentsView, session, type WebContents } from "electron";

import type { PanelShortcut, WebPageFound, WebPageKey, WebPageOpenedEvent, WebPageState } from "../../src/desktopHostContract";
import { clampBounds } from "./browserPolicy";
import { PICK_SCRIPT, PICK_WORLD, STOP_PICK_SCRIPT, pickedElement, type PickedElement } from "./pickElement";
import { forwardPanelShortcuts } from "./panelShortcuts";
import { isWebUrl } from "./surfacePolicy";

export const WEB_PAGE_PARTITION = "persist:synchord-web";

/** Pages open at once: each is a renderer process. */
export const MAX_PAGES = 16;
const MAX_POPUPS = 8;
/** How long an element may take to be pointed out before the pick gives up. */
const PICK_MS = 120_000;
/** The zoom steps a browser offers, as factors. */
const ZOOM_STEPS = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3];

export interface WebPageHost {
  workbench(): BrowserWindow | undefined;
  send(event: "web-page-state", payload: WebPageState): void;
  /** A page opened a link in a new tab. */
  opened(payload: WebPageOpenedEvent): void;
  /** A page arrived at an address, or learned its title: the history's. */
  visited(url: string, title: string): void;
  retitled(url: string, title: string): void;
  /** A page named its icons (Chromium's page-favicon-updated): its site's, for the new tab. */
  iconsDeclared(url: string, icons: string[]): void;
  /** A panel shortcut pressed while the page had the keyboard. */
  shortcut(action: PanelShortcut): void;
  /** A search in a page found something, or nothing. */
  found(payload: WebPageFound): void;
  /** A key of the page's toolbar pressed while the page had the keyboard. */
  pageKey(payload: WebPageKey): void;
  /** A page closed: whatever it was lent to gives it up. */
  closed(page: string): void;
  openExternal(url: string): void;
}

interface Page {
  id: string;
  /** The address asked for, until the page reports one of its own. */
  requested: string;
  view: WebContentsView;
  window: BrowserWindow;
  popups: Set<BrowserWindow>;
  error?: string;
  /** Where the page is drawn now, while it is shown. */
  bounds?: { x: number; y: number; width: number; height: number };
  /** An element is being pointed out on it. */
  picking?: boolean;
}

function webUrl(value: unknown): string {
  if (typeof value !== "string" || value.length > 8192 || !isWebUrl(value)) throw new Error("Only http and https pages open here.");
  return value;
}

export class WebPages {
  private readonly pages = new Map<string, Page>();
  private next = 1;
  private disposed = false;

  constructor(private readonly host: WebPageHost) {}

  list(): WebPageState[] {
    return [...this.pages.values()].map((page) => this.state(page));
  }

  /** A new page at `url`, hidden until the panel places it. */
  open(url: unknown): WebPageState {
    return this.state(this.create(webUrl(url)));
  }

  /** A link followed in the workbench, as a new page the panel shows at once. */
  follow(url: unknown): void {
    this.host.opened({ page: this.open(url) });
  }

  /** Shows the page over `bounds`; `null` hides it and keeps it. */
  setBounds(id: unknown, bounds: unknown): WebPageState {
    const page = this.require(id);
    if (bounds === null || bounds === undefined) {
      page.bounds = undefined;
      page.view.setVisible(false);
      return this.state(page);
    }
    if (page.window.isDestroyed()) throw new Error("The workbench is closing.");
    const [width, height] = page.window.getContentSize();
    const clamped = clampBounds(bounds, { width, height });
    if (!clamped) throw new Error("The page's rectangle was not usable.");
    page.view.setBounds(clamped);
    const shown = clamped.width > 0 && clamped.height > 0;
    page.bounds = shown ? clamped : undefined;
    page.view.setVisible(shown);
    return this.state(page);
  }

  /**
   * A page to lend to a conversation's Agent: its view, and
   * where its tab draws it. Lending is the Agent browser's; this only hands
   * the page over, still the tab's to place and close.
   */
  lend(id: unknown): { page: string; view: WebContentsView; bounds: () => { x: number; y: number; width: number; height: number } | undefined } {
    const page = this.require(id);
    return { page: page.id, view: page.view, bounds: () => this.pages.get(page.id) === page ? page.bounds : undefined };
  }

  /** What the user typed in the page's address bar. */
  load(id: unknown, url: unknown): WebPageState {
    const page = this.require(id);
    const target = webUrl(url);
    page.error = undefined;
    page.requested = target;
    void page.view.webContents.loadURL(target).catch(() => { /* did-fail-load reports it. */ });
    return this.state(page);
  }

  navigate(id: unknown, action: unknown): WebPageState {
    const page = this.require(id);
    const contents = page.view.webContents;
    if (action === "back") { if (contents.navigationHistory.canGoBack()) contents.navigationHistory.goBack(); }
    else if (action === "forward") { if (contents.navigationHistory.canGoForward()) contents.navigationHistory.goForward(); }
    else if (action === "reload") contents.reload();
    else if (action === "stop") contents.stop();
    else throw new Error("Unknown page navigation.");
    return this.state(page);
  }

  /** Finds `text` in the page; an empty search clears what was found. */
  find(id: unknown, text: unknown, forward: unknown, findNext: unknown): void {
    const contents = this.require(id).view.webContents;
    if (typeof text !== "string" || !text || text.length > 1000) {
      contents.stopFindInPage("clearSelection");
      return;
    }
    contents.findInPage(text, { forward: forward !== false, findNext: findNext === true });
  }

  stopFind(id: unknown): void {
    this.require(id).view.webContents.stopFindInPage("clearSelection");
  }

  /**
   * Lets the user point out an element of the page: resolves
   * with it, or null when they gave up, pressed Escape or took too long. One
   * at a time per page; the page gets the keyboard so Escape reaches it.
   */
  async pick(id: unknown): Promise<PickedElement | null> {
    const page = this.require(id);
    if (page.picking) throw new Error("An element is already being pointed out on this page.");
    page.picking = true;
    const contents = page.view.webContents;
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      contents.focus();
      const expired = new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), PICK_MS); });
      const answer = await Promise.race([contents.executeJavaScriptInIsolatedWorld(PICK_WORLD, [{ code: PICK_SCRIPT }]), expired]);
      if (answer === null) this.stopPick(page.id);
      return pickedElement(answer) ?? null;
    } catch {
      // The page went away or navigated while the user was choosing.
      return null;
    } finally {
      clearTimeout(timer);
      page.picking = false;
    }
  }

  /** Ends a pick from the toolbar, as Escape in the page would. */
  stopPick(id: unknown): void {
    const page = this.pages.get(String(id));
    if (!page || page.view.webContents.isDestroyed()) return;
    void page.view.webContents.executeJavaScriptInIsolatedWorld(PICK_WORLD, [{ code: STOP_PICK_SCRIPT }]).catch(() => undefined);
  }

  /** One of a browser's zoom steps in or out, or back to 100%. */
  zoom(id: unknown, action: unknown): WebPageState {
    const page = this.require(id);
    const contents = page.view.webContents;
    const now = contents.getZoomFactor();
    let next: number;
    if (action === "in") next = ZOOM_STEPS.find((step) => step > now + 0.001) ?? ZOOM_STEPS.at(-1)!;
    else if (action === "out") next = [...ZOOM_STEPS].reverse().find((step) => step < now - 0.001) ?? ZOOM_STEPS[0];
    else if (action === "reset") next = 1;
    else throw new Error("Unknown zoom.");
    contents.setZoomFactor(next);
    return this.state(page);
  }

  /**
   * Everything the pages' profile keeps -- cookies and so every sign-in,
   * site storage, the cache. The history is the host's to clear with it.
   */
  async clearData(): Promise<void> {
    const profile = session.fromPartition(WEB_PAGE_PARTITION);
    await profile.clearStorageData();
    await profile.clearCache();
  }

  /** The page's address, in the user's own browser. Only https leaves the app. */
  openExternal(id: unknown): void {
    const url = this.require(id).view.webContents.getURL();
    if (/^https:\/\//i.test(url)) this.host.openExternal(url);
  }

  /** The tab closed: the page goes; its site's login stays in the profile. */
  close(id: unknown): void {
    const page = typeof id === "string" ? this.pages.get(id) : undefined;
    if (page) this.destroy(page);
  }

  dispose(): void {
    this.disposed = true;
    for (const page of [...this.pages.values()]) this.destroy(page);
  }

  private require(id: unknown): Page {
    const page = typeof id === "string" ? this.pages.get(id) : undefined;
    if (!page) throw new Error("This page is not open.");
    return page;
  }

  private create(url: string): Page {
    const window = this.host.workbench();
    if (this.disposed || !window || window.isDestroyed()) throw new Error("The workbench is closing.");
    if (this.pages.size >= MAX_PAGES) throw new Error(`At most ${MAX_PAGES} pages can be open; close one first.`);
    const profile = session.fromPartition(WEB_PAGE_PARTITION);
    profile.setPermissionRequestHandler((_contents, permission, callback) => callback(permission === "clipboard-sanitized-write"));
    profile.setPermissionCheckHandler((_contents, permission) => permission === "clipboard-sanitized-write");
    const view = new WebContentsView({ webPreferences: {
      session: profile, sandbox: true, contextIsolation: true, nodeIntegration: false, webviewTag: false,
    } });
    const page: Page = { id: `page-${this.next++}`, requested: url, view, window, popups: new Set() };
    this.pages.set(page.id, page);
    window.contentView.addChildView(view);
    view.setVisible(false);
    this.protect(page, view.webContents, profile);
    const report = () => { if (this.pages.get(page.id) === page) this.host.send("web-page-state", this.state(page)); };
    const contents = view.webContents;
    for (const event of ["did-start-loading", "did-stop-loading", "did-navigate", "did-navigate-in-page", "page-title-updated"] as const) {
      contents.on(event as "did-start-loading", report);
    }
    contents.on("did-navigate", (_event, url) => this.host.visited(url, contents.getTitle()));
    contents.on("did-navigate-in-page", (_event, url, mainFrame) => { if (mainFrame) this.host.visited(url, contents.getTitle()); });
    contents.on("page-title-updated", (_event, title) => this.host.retitled(contents.getURL(), title));
    contents.on("page-favicon-updated", (_event, icons) => this.host.iconsDeclared(contents.getURL(), icons));
    contents.on("did-fail-load", (_event, code, message, _url, mainFrame) => {
      // -3 is an aborted load: a redirect or a navigation replacing this one.
      if (!mainFrame || code === -3) return;
      page.error = message;
      report();
    });
    contents.on("did-finish-load", () => { page.error = undefined; report(); });
    forwardPanelShortcuts(contents, (action) => this.host.shortcut(action));
    // Ctrl/Cmd+F finds in the page and Ctrl/Cmd+L goes to its address bar, as
    // in a browser; both are the toolbar's, which the page cannot reach.
    contents.on("before-input-event", (event, input) => {
      if (input.type !== "keyDown" || !(input.control || input.meta) || input.shift || input.alt) return;
      const key = input.key.toLowerCase();
      if (key !== "f" && key !== "l") return;
      event.preventDefault();
      this.host.pageKey({ page: page.id, key: key === "f" ? "find" : "address" });
    });
    contents.on("found-in-page", (_event, result) => this.host.found({ page: page.id, matches: result.matches, active: result.activeMatchOrdinal }));
    void contents.loadURL(url).catch(() => { /* did-fail-load reports it. */ });
    return page;
  }

  private protect(page: Page, contents: WebContents, profile: Electron.Session): void {
    const navigate = (event: Electron.Event, url: string) => { if (!isWebUrl(url)) event.preventDefault(); };
    contents.on("will-navigate", navigate);
    contents.on("will-redirect", navigate);
    contents.setWindowOpenHandler(({ url, disposition }) => {
      if (!isWebUrl(url) || this.disposed) return { action: "deny" };
      // A sized popup is a sign-in window that talks back to its opener: it
      // stays a window. Anything else is a new tab, in the panel.
      if (disposition === "new-window") {
        if (page.popups.size >= MAX_POPUPS) return { action: "deny" };
        return { action: "allow", overrideBrowserWindowOptions: {
          autoHideMenuBar: true,
          webPreferences: { session: profile, sandbox: true, contextIsolation: true, nodeIntegration: false, webviewTag: false },
        } };
      }
      try {
        const opened = this.create(url);
        this.host.opened({ page: this.state(opened), opener: page.id });
      } catch {
        // Too many pages, or closing: the link does nothing rather than
        // opening a window nobody placed.
      }
      return { action: "deny" };
    });
    contents.on("did-create-window", (child) => {
      page.popups.add(child);
      this.protect(page, child.webContents, profile);
      child.on("closed", () => page.popups.delete(child));
    });
  }

  private destroy(page: Page): void {
    this.pages.delete(page.id);
    this.host.closed(page.id);
    for (const popup of page.popups) if (!popup.isDestroyed()) popup.destroy();
    page.popups.clear();
    if (!page.window.isDestroyed()) page.window.contentView.removeChildView(page.view);
    if (!page.view.webContents.isDestroyed()) page.view.webContents.close({ waitForBeforeUnload: false });
  }

  private state(page: Page): WebPageState {
    const contents = page.view.webContents;
    if (contents.isDestroyed()) return { page: page.id, url: page.requested, title: "", loading: false, canGoBack: false, canGoForward: false };
    return {
      page: page.id,
      url: contents.getURL() || page.requested,
      title: contents.getTitle(),
      loading: contents.isLoading(),
      canGoBack: contents.navigationHistory.canGoBack(),
      canGoForward: contents.navigationHistory.canGoForward(),
      ...(page.error ? { error: page.error } : {}),
      ...(Math.abs(contents.getZoomFactor() - 1) > 0.001 ? { zoom: Math.round(contents.getZoomFactor() * 100) } : {}),
    };
  }
}
