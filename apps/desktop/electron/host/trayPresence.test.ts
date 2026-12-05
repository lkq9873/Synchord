import { EventEmitter } from "node:events";

import { beforeEach, describe, expect, it, vi } from "vitest";

const runtime = vi.hoisted(() => ({ trays: [] as any[], menus: [] as any[] }));
vi.mock("electron", async () => {
  const { EventEmitter: Emitter } = await import("node:events");
  class Tray extends Emitter {
    destroyed = false;
    setToolTip = vi.fn();
    setContextMenu = vi.fn();
    destroy = vi.fn(() => { this.destroyed = true; });
    setImage = vi.fn();
    isDestroyed = () => this.destroyed;
    constructor(public image: unknown) { super(); runtime.trays.push(this); }
  }
  const Menu = { buildFromTemplate: (template: any[]) => { const menu = { template }; runtime.menus.push(menu); return menu; } };
  return { Tray, Menu };
});
import { TrayPresence, validTrayLabels } from "./trayPresence";

class FakeWindow extends EventEmitter {
  minimized = false;
  destroyed = false;
  visible = true;
  hide = vi.fn(() => { this.visible = false; });
  show = vi.fn(() => { this.visible = true; this.emit("show"); });
  restore = vi.fn(() => { this.minimized = false; this.emit("restore"); });
  focus = vi.fn();
  isMinimized = () => this.minimized;
  isDestroyed = () => this.destroyed;
  minimize() { this.minimized = true; this.emit("minimize"); }
  /** As the close button, Alt+F4 or `close()` does: gone unless a listener keeps it. */
  close(): boolean {
    const event = { defaultPrevented: false, preventDefault() { this.defaultPrevented = true; } };
    this.emit("close", event);
    if (event.defaultPrevented) return false;
    this.destroyed = true;
    this.emit("closed");
    return true;
  }
}

function setup(options: { enabled?: boolean; icon?: () => Promise<unknown> } = {}) {
  const state = { enabled: options.enabled ?? true };
  const window = new FakeWindow();
  const quit = vi.fn(() => { window.close(); });
  const tray = new TrayPresence({ enabled: () => state.enabled, title: "Synchord", icon: (options.icon ?? (async () => "icon")) as any, quit });
  tray.attach(window as any);
  return { tray, window, quit, state };
}
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => { runtime.trays.length = 0; runtime.menus.length = 0; });

describe("Synchord in the notification area", () => {
  it("is there from the start, and minimizing stays the taskbar's", async () => {
    const { window } = setup();
    await settle();
    const [icon] = runtime.trays;
    expect(icon.setToolTip).toHaveBeenCalledWith("Synchord");
    window.minimize();
    await settle();
    expect(window.hide).not.toHaveBeenCalled();
    expect(icon.destroy).not.toHaveBeenCalled();
    expect(runtime.trays).toHaveLength(1);
  });

  it("keeps running behind the icon when the window is closed, and comes back on a click", async () => {
    const { window, quit } = setup();
    await settle();
    expect(window.close()).toBe(false);
    expect(window.hide).toHaveBeenCalledOnce();
    expect(window.destroyed).toBe(false);
    expect(quit).not.toHaveBeenCalled();
    const [icon] = runtime.trays;
    window.minimized = true;
    icon.emit("click");
    expect(window.restore).toHaveBeenCalled();
    expect(window.show).toHaveBeenCalled();
    expect(window.focus).toHaveBeenCalled();
    // Back on screen, the icon stays: it is Synchord's for as long as it runs.
    expect(icon.destroy).not.toHaveBeenCalled();
  });

  it("quits from the icon's menu only, in the reader's words", async () => {
    const { tray, window, quit } = setup();
    tray.setLabels({ open: "打开 Synchord", quit: "退出 Synchord" });
    await settle();
    const menu = runtime.menus.at(-1);
    expect(menu.template.map((item: any) => item.label)).toEqual(["打开 Synchord", undefined, "退出 Synchord"]);
    window.close();
    menu.template[0].click();
    expect(window.show).toHaveBeenCalledOnce();
    menu.template[2].click();
    expect(quit).toHaveBeenCalledOnce();
    // The quit's own close goes through, and the icon goes with the window.
    expect(window.destroyed).toBe(true);
    expect(runtime.trays[0].destroy).toHaveBeenCalled();
  });

  it("lets the window close once a quit has begun some other way", async () => {
    const { tray, window } = setup();
    await settle();
    tray.release();
    expect(window.close()).toBe(true);
    expect(window.hide).not.toHaveBeenCalled();
  });

  it("closes for good where there is no icon to come back by", async () => {
    // Switched off: no icon, and closing is quitting, as on every other platform.
    const off = setup({ enabled: false });
    await settle();
    expect(runtime.trays).toHaveLength(0);
    expect(off.window.close()).toBe(true);
    // An icon that could not be made, or is not made yet.
    const failed = setup({ icon: () => Promise.reject(new Error("no icon")) });
    await settle();
    expect(failed.window.close()).toBe(true);
    const early = setup({ icon: () => new Promise(() => undefined) });
    expect(early.window.close()).toBe(true);
    expect(runtime.trays).toHaveLength(0);
  });

  it("follows the switch while Synchord runs", async () => {
    const { tray, window, state } = setup();
    await settle();
    state.enabled = false;
    tray.refresh();
    expect(runtime.trays[0].destroy).toHaveBeenCalled();
    state.enabled = true;
    tray.refresh();
    tray.refresh();
    await settle();
    expect(runtime.trays).toHaveLength(2);
    expect(window.close()).toBe(false);
  });

  it("takes only short one-line labels", () => {
    expect(validTrayLabels({ open: "Open", quit: "Quit" })).toBe(true);
    expect(validTrayLabels({ open: "Open\n", quit: "Quit" })).toBe(false);
    expect(validTrayLabels({ open: "x".repeat(81), quit: "Quit" })).toBe(false);
    expect(validTrayLabels(undefined)).toBe(false);
  });
});

it("draws its icon again when the taskbar's mode changes, and nothing without an icon", async () => {
  let shade = "white";
  const tray = new TrayPresence({ enabled: () => true, title: "Synchord", icon: (async () => `glyph-${shade}`) as never, quit: vi.fn() });
  tray.restyle();
  const window = new FakeWindow();
  tray.attach(window as never);
  await vi.waitFor(() => expect(runtime.trays).toHaveLength(1));
  expect(runtime.trays[0].image).toBe("glyph-white");
  shade = "black";
  tray.restyle();
  await vi.waitFor(() => expect(runtime.trays[0].setImage).toHaveBeenCalledWith("glyph-black"));
});
