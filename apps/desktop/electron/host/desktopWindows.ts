import { BrowserWindow, Menu, screen } from "electron";
import { COMPANION_WINDOW, COMPANION_WINDOW_LIMITS, type CompanionAnchor, type CompanionPlace, type DesktopEvent, type DesktopSurface } from "../../src/desktopHostContract";
import { isSurfaceUrl } from "./surfacePolicy";

interface WindowHost {
  pageUrl(page: string): string;
  preloadFor(surface: DesktopSurface): string;
  surfaces: Map<number, DesktopSurface>;
  send(surface: DesktopSurface, event: DesktopEvent, payload: unknown): boolean;
  workbench(): BrowserWindow | undefined;
  title: string;
  devServer?: string;
  /** An acceptance run: the companion, too, is placed off every screen. */
  offscreen: boolean;
  /** Whether the companion may let clicks through: it needs the pointer's moves forwarded, which Electron does on Windows and macOS. */
  pointerThrough: boolean;
}

/** Auxiliary windows never own service traffic or approval decisions. */
export class DesktopWindows {
  private companion?: BrowserWindow;
  /** Where the window was when the pet's current drag began. */
  private drag?: { id: number; x: number; y: number };
  private disposed = false;
  private companionVisible = false;
  /** The size the companion's pet last asked for; the person cannot resize it. */
  private companionSize: { width: number; height: number } = { ...COMPANION_WINDOW };

  constructor(private readonly host: WindowHost) {}

  private register(window: BrowserWindow, surface: DesktopSurface): void {
    const id = window.webContents.id;
    this.host.surfaces.set(id, surface);
    window.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    window.webContents.on("will-navigate", (event, url) => {
      if (!isSurfaceUrl(url, surface, this.host.devServer)) event.preventDefault();
    });
    window.on("closed", () => this.host.surfaces.delete(id));
  }

  setCompanionVisible(visible: boolean): void {
    if (this.disposed) return;
    this.companionVisible = visible;
    if (!visible) { this.companion?.hide(); return; }
    if (this.companion && !this.companion.isDestroyed()) { this.companion.showInactive(); return; }
    const offscreen = this.host.offscreen;
    const window = new BrowserWindow({
      ...this.companionSize, minWidth: COMPANION_WINDOW_LIMITS.width[0], minHeight: COMPANION_WINDOW_LIMITS.height[0],
      ...(offscreen ? { x: -32000, y: -32000 } : {}),
      frame: false, transparent: true, alwaysOnTop: true, skipTaskbar: true,
      resizable: false, show: false, hasShadow: false, title: `${this.host.title} — Companion`,
      webPreferences: { preload: this.host.preloadFor("companion"), sandbox: true, contextIsolation: true, nodeIntegration: false, webviewTag: false, ...(offscreen ? { backgroundThrottling: false } : {}) },
    });
    this.companion = window;
    this.register(window, "companion");
    window.on("move", () => {
      const [x, y] = window.getPosition();
      this.host.send("companion", "companion-moved", { x, y });
    });
    window.once("ready-to-show", () => { if (!window.isDestroyed() && this.companion === window && this.companionVisible) window.showInactive(); });
    window.on("closed", () => { if (this.companion === window) this.companion = undefined; });
    void window.loadURL(this.host.pageUrl("companion.html"));
  }

  /**
   * Follows the pet being dragged. Native drag regions swallow the pointer
   * events the pet's hover needs, so the page reports how far the pointer
   * has gone since the drag began, and the window goes to where it was then
   * plus that distance, at its own size. Moved step by step, each step was
   * rounded through Windows' display scaling: the window grew and its status
   * and caption drifted apart as it was dragged (reported from use).
   */
  dragCompanion(drag: number, dx: number, dy: number): void {
    const window = this.companion;
    if (!window || window.isDestroyed()) return;
    if (this.drag?.id !== drag) {
      const [x, y] = window.getPosition();
      this.drag = { id: drag, x, y };
    }
    window.setBounds({ x: Math.round(this.drag.x + dx), y: Math.round(this.drag.y + dy), ...this.companionSize });
  }

  /**
   * Moves the companion by (dx, dy) within the work area of the screen it is
   * on, for its own walks and throws, and says where it stands and the area
   * it may move in. It keeps its size, as a drag does. An acceptance run's
   * companion, off every screen, stays where it is.
   */
  nudgeCompanion(dx: number, dy: number): CompanionPlace | null {
    const window = this.companion;
    if (this.host.offscreen || !window || window.isDestroyed()) return null;
    const now = window.getBounds();
    const area = screen.getDisplayMatching(now).workArea;
    const { width, height } = this.companionSize;
    const x = Math.round(Math.min(area.x + area.width - width, Math.max(area.x, now.x + dx)));
    const y = Math.round(Math.min(area.y + area.height - height, Math.max(area.y, now.y + dy)));
    if (x !== now.x || y !== now.y) window.setBounds({ x, y, width, height });
    return { x, y, width, height, area: { x: area.x, y: area.y, width: area.width, height: area.height } };
  }

  /**
   * Where the companion stands and its screen's work area, moving nothing:
   * what goes beside her is placed by the room around her. An acceptance
   * run's companion, off every screen, has none.
   */
  companionPlace(): CompanionPlace | null {
    const window = this.companion;
    if (this.host.offscreen || !window || window.isDestroyed()) return null;
    const now = window.getBounds();
    const area = screen.getDisplayMatching(now).workArea;
    return { x: now.x, y: now.y, width: now.width, height: now.height, area: { x: area.x, y: area.y, width: area.width, height: area.height } };
  }

  /**
   * Lets clicks through the companion window where its page finds nothing
   * of the pet under the pointer, so the space around a tall companion does
   * not cover what is behind it, or takes them back. The pointer's moves
   * are still forwarded while they pass through: that is how the page sees
   * it come back over the pet.
   */
  companionPointerThrough(through: boolean): void {
    const window = this.companion;
    if (!this.host.pointerThrough || !window || window.isDestroyed()) return;
    window.setIgnoreMouseEvents(through, through ? { forward: true } : undefined);
  }

  /**
   * Gives the companion window the size its pet asks for (a video companion
   * stands taller than a frame one, and grows by her labels and her card),
   * keeping `anchor` in place: the middle of its bottom edge, where the pet
   * stands, or the bottom corner away from a card beside her. She grows from
   * where she was put rather than moving. A frame companion, naming no
   * anchor, keeps its top on its screen; a video one has placed her labels by
   * the room around her, and the screen's top pushing her window would move
   * her (reported from use: down for good, a little more at each
   * hover).
   */
  layoutCompanion(width: number, height: number, anchor?: CompanionAnchor): void {
    if (this.companionSize.width === width && this.companionSize.height === height) return;
    this.companionSize = { width, height };
    const window = this.companion;
    if (!window || window.isDestroyed()) return;
    const now = window.getBounds();
    const x = anchor === "bottom-left" ? now.x : anchor === "bottom-right" ? now.x + now.width - width : Math.round(now.x + (now.width - width) / 2);
    const next = { x, y: now.y + now.height - height, width, height };
    if (anchor === undefined) {
      const area = screen.getDisplayMatching(now).workArea;
      const onScreen = now.x < area.x + area.width && now.x + now.width > area.x && now.y < area.y + area.height && now.y + now.height > area.y;
      if (onScreen) next.y = Math.max(area.y, next.y);
    }
    // A drag under way goes on from where the window now is: she put her
    // card away as she was picked up, and the next step of the drag would
    // otherwise put the window back where the wider one began.
    if (this.drag) { this.drag.x += next.x - now.x; this.drag.y += next.y - now.y; }
    window.setBounds(next);
  }

  /**
   * The pet's own menu, at the pointer: back to the workbench, or close the
   * companion, which the workbench then keeps closed.
   */
  companionMenu(labels: { open: string; close: string }): void {
    const window = this.companion;
    if (!window || window.isDestroyed()) return;
    Menu.buildFromTemplate([
      { label: labels.open, click: () => this.showWorkbench() },
      { type: "separator" },
      { label: labels.close, click: () => {
        this.setCompanionVisible(false);
        this.host.send("workbench", "companion-closed", null);
      } },
    ]).popup({ window });
  }

  openSession(sessionId: string): void {
    this.showWorkbench();
    this.host.send("workbench", "companion-open-session", sessionId);
  }

  showWorkbench(): void {
    const window = this.host.workbench();
    if (!window || window.isDestroyed()) return;
    if (window.isMinimized()) window.restore();
    window.show(); window.focus();
  }
  dispose(): void {
    this.disposed = true;
    this.companion?.destroy();
    this.companion = undefined;
  }
}
