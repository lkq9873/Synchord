import { Menu, Tray, type BrowserWindow, type NativeImage } from "electron";

export interface TrayLabels {
  open: string;
  quit: string;
}

interface TrayHost {
  /** Whether closing the window leaves Synchord running behind its icon now. */
  enabled(): boolean;
  /** The window's name, as the icon's tooltip. */
  title: string;
  icon(): Promise<NativeImage>;
  /** Ends Synchord: the window closes for good and the service stops. */
  quit(): void;
}

/**
 * Synchord's icon in the notification area for as long as it runs (Windows;
 * as Claude's desktop does). Minimizing is
 * the taskbar's, as for any window. Closing the window hides it and leaves
 * Synchord running behind the icon -- conversations go on, and the phone
 * still reaches it -- until the icon's menu quits. A click on the icon, a
 * second launch or the pet brings the window back.
 *
 * The window is hidden only while the icon is there to bring it back: with
 * the switch off, or an icon that could not be made, closing is quitting.
 */
export class TrayPresence {
  private tray?: Tray;
  private window?: BrowserWindow;
  private placing = false;
  private leaving = false;
  private labels: TrayLabels = { open: "Open Synchord", quit: "Quit Synchord" };

  constructor(private readonly host: TrayHost) {}

  attach(window: BrowserWindow): void {
    this.window = window;
    window.on("close", (event) => {
      if (this.leaving || !this.tray || !this.host.enabled()) return;
      event.preventDefault();
      window.hide();
    });
    window.on("closed", () => this.remove());
    this.refresh();
  }

  /** Follows the switch: the icon is there while closing keeps Synchord running. */
  refresh(): void {
    if (!this.host.enabled() || this.leaving) return this.remove();
    if (this.tray || this.placing) return;
    this.placing = true;
    void this.host.icon().then((icon) => {
      this.placing = false;
      const window = this.window;
      // Switched off, quitting or closed while the icon was read.
      if (this.tray || this.leaving || !this.host.enabled() || !window || window.isDestroyed()) return;
      this.tray = new Tray(icon);
      this.tray.setToolTip(this.host.title);
      this.tray.setContextMenu(this.menu());
      this.tray.on("click", () => this.bringBack());
    }, () => { this.placing = false; });
  }

  /** Draws the icon again, as the host now reads it: the taskbar's mode changed. */
  restyle(): void {
    const tray = this.tray;
    if (!tray) return;
    void this.host.icon().then((icon) => { if (this.tray === tray && !tray.isDestroyed()) tray.setImage(icon); }, () => undefined);
  }

  /** A quit has begun, however it was asked for: closing closes again. */
  release(): void {
    this.leaving = true;
  }

  /** The menu's words, in the reader's language. */
  setLabels(labels: TrayLabels): void {
    this.labels = labels;
    this.tray?.setContextMenu(this.menu());
  }

  private menu(): Menu {
    return Menu.buildFromTemplate([
      { label: this.labels.open, click: () => this.bringBack() },
      { type: "separator" },
      { label: this.labels.quit, click: () => { this.release(); this.host.quit(); } },
    ]);
  }

  private bringBack(): void {
    const window = this.window;
    if (!window || window.isDestroyed()) return;
    if (window.isMinimized()) window.restore();
    window.show();
    window.focus();
  }

  private remove(): void {
    this.tray?.destroy();
    this.tray = undefined;
  }
}

/** Menu words: short, one line. */
export function validTrayLabels(value: unknown): value is TrayLabels {
  const label = (text: unknown) => typeof text === "string" && text.length > 0 && text.length <= 80 && !/[\u0000-\u001f]/.test(text);
  return Boolean(value) && typeof value === "object" && label((value as TrayLabels).open) && label((value as TrayLabels).quit);
}
