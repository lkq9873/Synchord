/**
 * The embedded browser: one page the user and an Agent operate together.
 *
 * The page is a `WebContentsView` owned by the main process and positioned by
 * the workbench, so it is *in* Synchord rather than beside it. Both sides drive
 * the same document -- an Agent's click lands on the page the user is looking
 * at, and a page the user scrolled is the page the next inspection describes.
 *
 * What the host owns, and the renderer therefore cannot bypass:
 *
 * - **Where it may point.** http and https only. `file:` would read the disk
 *   and `synchord:` is the application's own origin; either would turn the pane
 *   into a way to drive Synchord itself.
 * - **What an action may hit.** An element is re-found by selector, its name is
 *   checked against the one that was approved, and a click is refused if
 *   anything covers the point. An approval names a button, not a coordinate.
 * - **When a reference expires.** Navigating, taking control and stopping all
 *   bump a generation. An action carrying an older one is refused rather than
 *   landing on whatever now occupies that position.
 * - **Who is driving.** The user can take control at any time, which stops the
 *   Agent mid-sequence. Returning control is a user action; nothing the Agent
 *   does gives it back.
 *
 * Nothing here executes an Agent's script in the page. The only code that runs
 * in the document is this file's own, in an isolated world, so a hostile page
 * cannot answer an inspection with a list of elements it made up.
 */
import { WebContentsView, session, type BrowserWindow, type WebContents } from "electron";

import type { PanelShortcut } from "../../src/desktopHostContract";
import { SNAPSHOT_SCRIPT, clickScript, locateScript, typeScript, type PageSnapshot } from "./browserPage";
import {
  BROWSER_LIMITS,
  BrowserFailure,
  browsableTarget,
  clampBounds,
  encodeRef,
  insertableText,
  isBrowsableUrl,
  parseRef,
  type PaneBounds,
} from "./browserPolicy";
import { forwardPanelShortcuts } from "./panelShortcuts";

/** The isolated world the inspection scripts run in. 0 is the page's own. */
const SYNCHORD_WORLD = 1_9_74;

export type BrowserOwner = "user" | "agent";

export interface BrowserPageState {
  browserId: string;
  sessionId: string;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  generation: number;
  owner: BrowserOwner;
  error?: string;
  /** Set while this is a page of the user's own, lent to the conversation. */
  shared?: { page: string; origin: string; suspended: boolean };
}

/**
 * A page of the user's own, lent to one conversation's Agent from its
 * panel tab: the view stays the tab's, and so does where it is drawn.
 */
export interface LentPage {
  page: string;
  view: WebContentsView;
  /** Where the page's tab has it on screen, or nothing while not shown. */
  bounds(): PaneBounds | undefined;
}

/** A page's site as a URL origin, or nothing off the web. */
function webOrigin(raw: string): string | undefined {
  if (!isBrowsableUrl(raw)) return undefined;
  try {
    return new URL(raw).origin;
  } catch {
    return undefined;
  }
}

export interface BrowserElement {
  ref: string;
  tag: string;
  role: string;
  name?: string;
  value?: string;
  editable: boolean;
  bounds: { x: number; y: number; width: number; height: number };
}

export interface BrowserSnapshot {
  state: BrowserPageState;
  /** What the page says right now, bounded. How a click's effect is observed. */
  text?: string;
  elements: BrowserElement[];
  omitted: number;
  viewport: { width: number; height: number };
}

export interface BrowserActionResult {
  state: BrowserPageState;
  /** What the element read after the action, when it holds a value. */
  value?: string;
}

export interface BrowserShot {
  state: BrowserPageState;
  dataUrl: string;
  width: number;
  height: number;
  bytes: number;
}

interface PaneHost {
  workbench(): BrowserWindow | undefined;
  send(event: "browser-state", payload: BrowserPageState): boolean;
  /** A panel shortcut pressed while the page had the keyboard. */
  shortcut?(action: PanelShortcut): void;
}

interface Pane {
  browserId: string;
  sessionId: string;
  view: WebContentsView;
  generation: number;
  owner: BrowserOwner;
  bounds?: PaneBounds;
  /** Selectors handed out by the inspection that set this generation. */
  elements: Map<number, { selector: string; name?: string; editable: boolean }>;
  error?: string;
  closed: boolean;
  /**
   * A lent page: the site it was lent on, whether it has left it, and how to
   * give it back untouched. Its view is not this class's to place or close.
   */
  shared?: { page: string; origin: string; suspended: boolean; bounds: () => PaneBounds | undefined; release: () => void };
}

let nextPaneId = 1;

export class BrowserPanes {
  private readonly panes = new Map<string, Pane>();
  private disposed = false;

  constructor(private readonly host: PaneHost) {}

  open(sessionId: string, target: string): BrowserPageState {
    if (this.disposed) throw new BrowserFailure("pageClosed");
    if (typeof sessionId !== "string" || !sessionId || sessionId.length > 128) {
      throw new BrowserFailure("unknownBrowser", "A browser page belongs to a conversation.");
    }
    const url = browsableTarget(target);
    if (!url) throw new BrowserFailure("blockedTarget");
    const existing = [...this.panes.values()].find((pane) => pane.sessionId === sessionId);
    if (existing) {
      this.onSharedSite(existing, url);
      this.invalidate(existing);
      void existing.view.webContents.loadURL(url).catch(() => undefined);
      return this.state(existing);
    }
    if (this.panes.size >= BROWSER_LIMITS.panes) throw new BrowserFailure("paneLimit");

    // Its own partition: an embedded page shares nothing with Chat's vendor
    // logins, and nothing it stores outlives the application.
    const profile = session.fromPartition(`synchord-browser-${sessionId}`);
    profile.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
    profile.setPermissionCheckHandler(() => false);
    const view = new WebContentsView({
      webPreferences: {
        session: profile,
        sandbox: true,
        contextIsolation: true,
        nodeIntegration: false,
        webviewTag: false,
        // No preload at all: the page gets no bridge, and the only Synchord
        // code that reaches it runs in an isolated world from this process.
      },
    });
    const pane: Pane = {
      browserId: `browser-${nextPaneId++}`,
      sessionId,
      view,
      generation: 1,
      owner: "agent",
      elements: new Map(),
      closed: false,
    };
    this.panes.set(pane.browserId, pane);
    // An Agent may be driving this page while the user is looking at something
    // else. A throttled renderer stops painting, and a renderer that is not
    // painting cannot be captured -- `capturePage` fails outright with "current
    // display surface not available".
    view.webContents.setBackgroundThrottling(false);
    this.protect(pane, view.webContents);
    forwardPanelShortcuts(view.webContents, (action) => this.host.shortcut?.(action));
    this.host.workbench()?.contentView.addChildView(view);
    // Hidden until the workbench places it. Giving it a placeholder rectangle
    // instead was tried and measured: the page then stayed pinned at that size
    // and every later `setBounds` left its viewport at 1x1, so an inspection
    // described a page two pixels wide.
    view.setVisible(false);
    void view.webContents.loadURL(url).catch(() => undefined);
    return this.state(pane);
  }

  close(browserId: unknown): void {
    const pane = this.panes.get(String(browserId));
    if (!pane) return;
    this.destroy(pane);
  }

  /**
   * Lends a page of the user's own to a conversation: the user's choice, made
   * on the page's tab. It takes the place of the conversation's
   * own page, on the site the page is on now and no other -- if the page
   * leaves that site, the Agent can no longer act on it until it is lent
   * again. Every action still needs the user's approval, as on the Agent's
   * own page. A page is lent to one conversation at a time.
   */
  share(sessionId: string, lent: LentPage): BrowserPageState {
    if (this.disposed) throw new BrowserFailure("pageClosed");
    if (typeof sessionId !== "string" || !sessionId || sessionId.length > 128) {
      throw new BrowserFailure("unknownBrowser", "A browser page belongs to a conversation.");
    }
    const contents = lent.view.webContents;
    if (contents.isDestroyed()) throw new BrowserFailure("pageClosed");
    const origin = webOrigin(contents.getURL());
    if (!origin) throw new BrowserFailure("blockedTarget", "Only a page on the web can be lent.");
    for (const pane of [...this.panes.values()]) if (pane.sessionId === sessionId || pane.shared?.page === lent.page) this.destroy(pane);
    const pane: Pane = {
      browserId: `browser-${nextPaneId++}`,
      sessionId,
      view: lent.view,
      generation: 1,
      owner: "agent",
      elements: new Map(),
      closed: false,
      shared: { page: lent.page, origin, suspended: false, bounds: lent.bounds, release: () => undefined },
    };
    this.panes.set(pane.browserId, pane);
    const started = (_event: Electron.Event, _url: string, _inPlace: boolean, mainFrame: boolean) => { if (mainFrame) this.invalidate(pane); };
    const arrived = (_event: Electron.Event, url: string) => {
      this.invalidate(pane);
      if (pane.shared && webOrigin(url) !== pane.shared.origin) pane.shared.suspended = true;
      this.publish(pane);
    };
    const moved = (_event: Electron.Event, _url: string, mainFrame: boolean) => { if (mainFrame) { this.invalidate(pane); this.publish(pane); } };
    // A download the page starts while the Agent has it is refused, as the
    // Agent's own page refuses every one: the person's profile would save it
    // into their Downloads folder without asking. Their other tabs share the
    // profile, so only this page's own downloads are stopped.
    const download = (event: Electron.Event, _item: Electron.DownloadItem, initiator: WebContents) => {
      if (initiator === contents) event.preventDefault();
    };
    const profile = contents.session;
    contents.on("did-start-navigation", started);
    contents.on("did-navigate", arrived);
    contents.on("did-navigate-in-page", moved);
    profile.on("will-download", download);
    // The Agent may be working while the user looks at another tab.
    contents.setBackgroundThrottling(false);
    pane.shared!.release = () => {
      contents.removeListener("did-start-navigation", started);
      contents.removeListener("did-navigate", arrived);
      contents.removeListener("did-navigate-in-page", moved);
      profile.removeListener("will-download", download);
      if (!contents.isDestroyed()) contents.setBackgroundThrottling(true);
    };
    this.publish(pane);
    return this.state(pane);
  }

  /** The page's tab took it back, or closed: the page stays the user's. */
  unshare(page: string): void {
    for (const pane of [...this.panes.values()]) if (pane.shared?.page === page) this.destroy(pane);
  }

  closeSession(sessionId: string): void {
    for (const pane of [...this.panes.values()]) if (pane.sessionId === sessionId) this.destroy(pane);
  }

  /**
   * Where the workbench wants the pane, or nowhere.
   *
   * A `WebContentsView` draws above the window's own document, so an approval
   * dialog cannot appear over it -- the renderer hides the pane instead, by
   * sending no rectangle. That is why "hidden" is a first-class argument here
   * rather than a zero-sized rectangle: a zero-sized page keeps running and
   * keeps a layout of zero, and the next inspection describes nothing.
   */
  setBounds(browserId: unknown, bounds: unknown): BrowserPageState {
    const pane = this.require(browserId);
    // A lent page is drawn where its own tab puts it.
    if (pane.shared) return this.state(pane);
    const window = this.host.workbench();
    if (!window || window.isDestroyed()) throw new BrowserFailure("pageClosed");
    if (bounds === null || bounds === undefined) {
      pane.bounds = undefined;
      pane.view.setVisible(false);
      return this.state(pane);
    }
    const [width, height] = window.getContentSize();
    const clamped = clampBounds(bounds, { width, height });
    if (!clamped) throw new BrowserFailure("blockedTarget", "The pane rectangle was not usable.");
    pane.bounds = clamped;
    pane.view.setBounds(clamped);
    pane.view.setVisible(clamped.width > 0 && clamped.height > 0);
    return this.state(pane);
  }

  async navigate(browserId: unknown, target: unknown): Promise<BrowserPageState> {
    const pane = this.require(browserId);
    const url = browsableTarget(typeof target === "string" ? target : "");
    if (!url) throw new BrowserFailure("blockedTarget");
    this.onSharedSite(pane, url);
    this.invalidate(pane);
    try {
      await pane.view.webContents.loadURL(url);
    } catch {
      // `did-fail-load` records the reason; a rejected load is still a state change.
    }
    return this.state(pane);
  }

  /**
   * Take the wheel, or give it back.
   *
   * Taking control invalidates every outstanding reference, because the user is
   * about to change the page underneath them. Returning it is only ever called
   * by the user: nothing an Agent sends can restore its own permission.
   */
  setOwner(browserId: unknown, owner: unknown): BrowserPageState {
    const pane = this.require(browserId);
    if (owner !== "user" && owner !== "agent") throw new BrowserFailure("notInteractive");
    if (pane.owner !== owner) {
      pane.owner = owner;
      this.invalidate(pane);
    }
    return this.state(pane);
  }

  /** Abandon everything outstanding without changing who is driving. */
  stop(browserId: unknown): BrowserPageState {
    const pane = this.require(browserId);
    if (!pane.view.webContents.isDestroyed()) pane.view.webContents.stop();
    this.invalidate(pane);
    return this.state(pane);
  }

  async inspect(browserId: unknown): Promise<BrowserSnapshot> {
    const pane = this.usable(browserId);
    const generation = pane.generation;
    const snapshot = (await this.run(pane, SNAPSHOT_SCRIPT)) as PageSnapshot | undefined;
    this.require(browserId);
    if (pane.generation !== generation) throw new BrowserFailure("staleReference");
    if (!snapshot || !Array.isArray(snapshot.elements)) throw new BrowserFailure("timedOut");
    // A fresh inspection is a fresh generation: references from the previous one
    // described a page that may no longer be arranged the same way.
    pane.generation += 1;
    pane.elements.clear();
    const elements: BrowserElement[] = snapshot.elements.slice(0, BROWSER_LIMITS.elements).map((element) => {
      pane.elements.set(element.index, { selector: element.selector, name: element.name, editable: element.editable });
      return {
        ref: encodeRef(pane.generation, element.index),
        tag: element.tag,
        role: element.role,
        name: element.name,
        value: element.value,
        editable: element.editable,
        bounds: element.bounds,
      };
    });
    return {
      state: this.state(pane),
      text: typeof snapshot.text === "string" ? snapshot.text : undefined,
      elements,
      omitted: Math.max(0, Number(snapshot.omitted) || 0),
      viewport: snapshot.viewport ?? { width: 0, height: 0 },
    };
  }

  async click(browserId: unknown, ref: unknown): Promise<BrowserActionResult> {
    const { pane, element } = this.resolve(browserId, ref);
    // The obstruction and identity checks happen first and are what keep the
    // click on the element that was approved; see `clickScript` for why the
    // event is dispatched rather than injected as operating-system input.
    await this.locate(pane, element);
    // Stop, takeover and navigation can arrive while the lookup is pending.
    this.resolve(browserId, ref);
    const clicked = (await this.run(pane, clickScript(element.selector, element.name))) as
      | { found?: boolean; failure?: "staleReference" | "notInteractive" | "obstructed" }
      | undefined;
    if (clicked?.failure) throw new BrowserFailure(clicked.failure);
    if (!clicked?.found) throw new BrowserFailure("elementNotFound");
    await settle();
    return { state: this.state(pane) };
  }

  async type(browserId: unknown, ref: unknown, text: unknown): Promise<BrowserActionResult> {
    const { pane, element } = this.resolve(browserId, ref);
    const insertable = insertableText(text);
    if (insertable === undefined) throw new BrowserFailure("tooLarge", "That text cannot be typed into a page.");
    if (!element.editable) throw new BrowserFailure("notInteractive");
    await this.locate(pane, element);
    this.resolve(browserId, ref);
    const typed = (await this.run(pane, typeScript(element.selector, insertable, element.name))) as
      | { found?: boolean; value?: unknown; failure?: "staleReference" | "notInteractive" | "obstructed" }
      | undefined;
    if (typed?.failure) throw new BrowserFailure(typed.failure);
    if (!typed?.found) throw new BrowserFailure("elementNotFound");
    await settle();
    return { state: this.state(pane), value: typeof typed.value === "string" ? typed.value : undefined };
  }

  /**
   * A PNG of what the user is looking at.
   *
   * It goes back as a data URL so the existing tool-image pipeline can carry
   * it: an Agent's screenshot should appear in the transcript the same way its
   * other image results do, not in a viewer of its own.
   */
  async screenshot(browserId: unknown): Promise<BrowserShot> {
    const pane = this.usable(browserId);
    if (pane.view.webContents.isDestroyed()) throw new BrowserFailure("pageClosed");
    const window = this.host.workbench();
    if (!this.boundsOf(pane) || !window || window.isDestroyed() || !window.isVisible() || window.isMinimized()) {
      throw new BrowserFailure("notInteractive", pane.shared
        ? "Show the lent page's tab in the Synchord window before taking a screenshot."
        : "Show the browser pane in the Synchord window before taking a screenshot.");
    }
    const generation = pane.generation;
    const png = await this.capture(pane);
    this.require(browserId);
    if (pane.generation !== generation) throw new BrowserFailure("staleReference");
    if (png.length > BROWSER_LIMITS.screenshotBytes) throw new BrowserFailure("tooLarge");
    // Read the dimensions from the PNG header rather than from whichever path
    // produced it, so the two capture routes cannot describe an image two ways.
    const width = png.length >= 24 ? png.readUInt32BE(16) : 0;
    const height = png.length >= 24 ? png.readUInt32BE(20) : 0;
    return {
      state: this.state(pane),
      dataUrl: `data:image/png;base64,${png.toString("base64")}`,
      width,
      height,
      bytes: png.length,
    };
  }

  list(): BrowserPageState[] {
    return [...this.panes.values()].map((pane) => this.state(pane));
  }

  describeElement(browserId: string, reference: string): { name?: string; editable: boolean } {
    return this.resolve(browserId, reference).element;
  }

  async ready(browserId: string, signal: AbortSignal): Promise<BrowserPageState> {
    const deadline = Date.now() + BROWSER_LIMITS.navigationMs;
    while (Date.now() < deadline) {
      if (signal.aborted) throw new BrowserFailure("staleReference", "The browser request was cancelled.");
      const pane = this.usable(browserId);
      const state = this.state(pane);
      if (state.error) throw new BrowserFailure("notInteractive", state.error);
      const bounds = this.boundsOf(pane);
      if (!state.loading && isBrowsableUrl(state.url) && bounds && bounds.width > 0 && bounds.height > 0) return state;
      await settle();
    }
    throw new BrowserFailure("timedOut", "Show this conversation's Browser panel, or the lent page's tab, and wait for the page to load.");
  }

  dispose(): void {
    this.disposed = true;
    for (const pane of [...this.panes.values()]) this.destroy(pane);
  }

  // -- internals ----------------------------------------------------------

  private require(browserId: unknown): Pane {
    const pane = this.panes.get(String(browserId));
    if (!pane || pane.closed) throw new BrowserFailure("unknownBrowser");
    if (pane.view.webContents.isDestroyed()) throw new BrowserFailure("pageClosed");
    return pane;
  }

  /** A pane an Agent may act on: a lent page must still be on its site. */
  private usable(browserId: unknown): Pane {
    const pane = this.require(browserId);
    if (pane.shared?.suspended) {
      throw new BrowserFailure("blockedTarget", `The lent page left ${pane.shared.origin}; lend it again from its tab to let the Agent use it.`);
    }
    return pane;
  }

  /** A lent page's own site is the only one an Agent may take it to. */
  private onSharedSite(pane: Pane, url: string): void {
    if (!pane.shared) return;
    if (pane.shared.suspended || webOrigin(url) !== pane.shared.origin) {
      throw new BrowserFailure("blockedTarget", `Only ${pane.shared.origin} was lent to this conversation.`);
    }
  }

  private boundsOf(pane: Pane): PaneBounds | undefined {
    return pane.shared ? pane.shared.bounds() : pane.bounds;
  }

  private resolve(browserId: unknown, ref: unknown): { pane: Pane; element: { selector: string; name?: string; editable: boolean } } {
    const pane = this.usable(browserId);
    if (pane.owner === "user") throw new BrowserFailure("controlHeldByUser");
    const parsed = parseRef(ref);
    if (!parsed || parsed.generation !== pane.generation) throw new BrowserFailure("staleReference");
    const element = pane.elements.get(parsed.index);
    if (!element) throw new BrowserFailure("staleReference");
    return { pane, element };
  }

  private async locate(pane: Pane, element: { selector: string; name?: string }): Promise<{ point: { x: number; y: number } }> {
    const located = (await this.run(pane, locateScript(element.selector, element.name))) as
      | { found?: boolean; matches?: boolean; covered?: boolean; visible?: boolean; blocker?: string;
          point?: { x: number; y: number }; viewport?: { width: number; height: number } }
      | undefined;
    if (!located?.found) throw new BrowserFailure("elementNotFound");
    if (!located.matches) throw new BrowserFailure("staleReference", "It is now a different element.");
    if (!located.visible) throw new BrowserFailure("notInteractive");
    if (located.covered) {
      const where = located.viewport ? ` The page is ${located.viewport.width}x${located.viewport.height}.` : "";
      throw new BrowserFailure("obstructed", `${located.blocker ?? "Something"} is in the way.${where}`);
    }
    if (!located.point) throw new BrowserFailure("elementNotFound");
    return { point: located.point };
  }

  /**
   * Capture the visible page, with a bounded Chromium fallback when Electron
   * has no surface yet. Hidden-window capture is not supported by the tested
   * Windows build; screenshot() reports that before starting either path.
   */
  private async capture(pane: Pane): Promise<Buffer> {
    const contents = pane.view.webContents;
    // The ordinary path, when the view has a capturable surface.
    try {
      const image = await withTimeout(contents.capturePage(), BROWSER_LIMITS.operationMs);
      if (!image.isEmpty()) return image.toPNG();
    } catch {
      // Fall through to the renderer's own capture below.
    }
    /**
     * A newly positioned view may not have a capturable surface. Chromium's
     * protocol is a second attempt, not a guarantee: both routes have failed
     * on a hidden Windows workbench, and a timeout remains an explicit error.
     *
     * The debugger is attached for the one command and detached immediately.
     * Nothing about it is exposed to the page: this is the host photographing a
     * document, not a document being granted a debugger.
     */
    const debug = contents.debugger;
    let attached = false;
    try {
      if (!debug.isAttached()) { debug.attach("1.3"); attached = true; }
      const shot = (await withTimeout(
        debug.sendCommand("Page.captureScreenshot", { format: "png", captureBeyondViewport: false }),
        BROWSER_LIMITS.operationMs,
      )) as { data?: string };
      if (!shot?.data) throw new BrowserFailure("timedOut", "The page produced no image.");
      return Buffer.from(shot.data, "base64");
    } catch (error) {
      if (error instanceof BrowserFailure) throw error;
      throw new BrowserFailure("timedOut", (error as Error).message);
    } finally {
      if (attached && debug.isAttached()) debug.detach();
    }
  }

  private async run(pane: Pane, script: string): Promise<unknown> {
    const contents = pane.view.webContents;
    if (contents.isDestroyed()) throw new BrowserFailure("pageClosed");
    try {
      return await withTimeout(
        contents.executeJavaScriptInIsolatedWorld(SYNCHORD_WORLD, [{ code: script }]),
        BROWSER_LIMITS.operationMs,
      );
    } catch (error) {
      if (error instanceof BrowserFailure) throw error;
      throw new BrowserFailure("timedOut", (error as Error).message);
    }
  }

  private invalidate(pane: Pane): void {
    pane.generation += 1;
    pane.elements.clear();
  }

  private state(pane: Pane): BrowserPageState {
    const contents = pane.view.webContents;
    const live = !pane.closed && !contents.isDestroyed();
    return {
      browserId: pane.browserId,
      sessionId: pane.sessionId,
      url: live ? contents.getURL() : "",
      title: live ? contents.getTitle() : "",
      loading: live ? contents.isLoading() : false,
      canGoBack: live ? contents.navigationHistory.canGoBack() : false,
      generation: pane.generation,
      owner: pane.owner,
      error: pane.error,
      ...(pane.shared ? { shared: { page: pane.shared.page, origin: pane.shared.origin, suspended: pane.shared.suspended } } : {}),
    };
  }

  private publish(pane: Pane): void {
    if (this.disposed || pane.closed) return;
    this.host.send("browser-state", this.state(pane));
  }

  private protect(pane: Pane, contents: WebContents): void {
    const navigate = (event: Electron.Event, url: string) => {
      if (!isBrowsableUrl(url)) event.preventDefault();
    };
    contents.on("will-navigate", navigate);
    contents.on("will-redirect", navigate);
    contents.on("did-start-navigation", (_event, _url, _inPlace, mainFrame) => {
      if (mainFrame) this.invalidate(pane);
    });
    // A popup would be a second page nobody positioned and nobody approved.
    contents.setWindowOpenHandler(() => ({ action: "deny" }));
    contents.session.on("will-download", (event) => event.preventDefault());
    const changed = () => {
      this.invalidate(pane);
      pane.error = undefined;
      this.publish(pane);
    };
    contents.on("did-navigate", changed);
    contents.on("did-navigate-in-page", changed);
    contents.on("did-finish-load", () => this.publish(pane));
    contents.on("did-fail-load", (_event, code, message, _url, mainFrame) => {
      if (!mainFrame || code === -3) return;
      pane.error = message;
      this.publish(pane);
    });
    contents.on("render-process-gone", () => {
      pane.error = "The browser page stopped.";
      this.invalidate(pane);
      this.publish(pane);
    });
  }

  private destroy(pane: Pane): void {
    if (pane.closed) return;
    pane.closed = true;
    pane.elements.clear();
    this.panes.delete(pane.browserId);
    // A lent page is its tab's: it stays where it is, as it is.
    if (pane.shared) {
      pane.shared.release();
      return;
    }
    const window = this.host.workbench();
    if (window && !window.isDestroyed()) window.contentView.removeChildView(pane.view);
    if (!pane.view.webContents.isDestroyed()) pane.view.webContents.close({ waitForBeforeUnload: false });
  }
}

function settle(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 60));
}

function withTimeout<T>(work: Promise<T>, ms: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(new BrowserFailure("timedOut")), ms);
    timer.unref?.();
    work.then(
      (value) => { clearTimeout(timer); resolve(value); },
      (error) => { clearTimeout(timer); reject(error as Error); },
    );
  });
}
