import { beforeEach, describe, expect, it, vi } from "vitest";

const runtime = vi.hoisted(() => ({ windows: [] as any[], views: [] as any[], profiles: new Map(), id: 0, menus: [] as any[] }));
vi.mock("electron", async () => {
  const { EventEmitter } = await import("node:events");
  class Contents extends EventEmitter {
    id = ++runtime.id;
    destroyed = false;
    loadURL = vi.fn(async (_url: string) => undefined);
    setWindowOpenHandler = vi.fn();
    isDestroyed = () => this.destroyed;
    close = vi.fn(() => { this.destroyed = true; });
    reload = vi.fn();
  }
  class Window extends EventEmitter {
    webContents = new Contents(); destroyed = false;
    contentView = { addChildView: vi.fn(), removeChildView: vi.fn() };
    show = vi.fn(); showInactive = vi.fn(); hide = vi.fn(); focus = vi.fn(); restore = vi.fn(); setTitle = vi.fn();
    getPosition = () => [30, 40]; setPosition = vi.fn(); setBounds = vi.fn(); getContentSize = () => [900, 700]; isMinimized = () => false;
    getBounds = () => ({ x: 30, y: 40, width: 248, height: 360 });
    setIgnoreMouseEvents = vi.fn();
    isDestroyed = () => this.destroyed;
    loadURL = this.webContents.loadURL;
    destroy = vi.fn(() => { this.destroyed = true; this.webContents.destroyed = true; this.emit("closed"); });
    constructor(public options: any) { super(); runtime.windows.push(this); }
  }
  class View { webContents = new Contents(); setBounds = vi.fn(); constructor(public options: any) { runtime.views.push(this); } }
  const Menu = { buildFromTemplate: (template: any[]) => { const menu = { template, popup: vi.fn() }; runtime.menus.push(menu); return menu; } };
  const screen = { getDisplayMatching: () => ({ workArea: { x: 0, y: 0, width: 1920, height: 1040 } }) };
  return { BrowserWindow: Window, WebContentsView: View, Menu, screen, session: { fromPartition: (id: string) => {
    if (!runtime.profiles.has(id)) runtime.profiles.set(id, { id, setPermissionRequestHandler: vi.fn(), setPermissionCheckHandler: vi.fn() });
    return runtime.profiles.get(id);
  } } };
});
import { DesktopWindows } from "./desktopWindows";
import { isSurfaceUrl, isWebUrl, linkDestination } from "./surfacePolicy";

function setup(offscreen = false, pointerThrough = true) {
  const workbench = { show: vi.fn(), hide: vi.fn(), focus: vi.fn(), isDestroyed: () => false, isMinimized: () => false };
  const host = { workbench: () => workbench as any, send: vi.fn(() => true), surfaces: new Map(),
    pageUrl: (page: string) => `synchord://workbench/${page}`, preloadFor: (surface: string) => `${surface}.cjs`, title: "Preview", offscreen, pointerThrough };
  return { manager: new DesktopWindows(host), host, workbench };
}
beforeEach(() => { runtime.windows.length = 0; runtime.views.length = 0; runtime.menus.length = 0; runtime.profiles.clear(); });
describe("auxiliary window ownership", () => {
  it("keeps companion status isolated and respects hiding before its renderer is ready", () => {
    const { manager, host } = setup();
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    manager.setCompanionVisible(false); window.emit("ready-to-show");
    expect(window.showInactive).not.toHaveBeenCalled();
    manager.setCompanionVisible(true);
    expect(window.showInactive).toHaveBeenCalledOnce();
    expect(host.surfaces.get(window.webContents.id)).toBe("companion");
    window.emit("move"); expect(host.send).toHaveBeenCalledWith("companion", "companion-moved", { x: 30, y: 40 });
    manager.dispose(); expect(host.surfaces.size).toBe(0);
  });
  it("opens the pet's menu over it: back to the workbench, or closed and kept closed", () => {
    const { manager, host, workbench } = setup();
    manager.companionMenu({ open: "Open Synchord", close: "Close the companion" });
    expect(runtime.menus).toHaveLength(0);
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    manager.companionMenu({ open: "Open Synchord", close: "Close the companion" });
    const [menu] = runtime.menus;
    expect(menu.popup).toHaveBeenCalledWith({ window });
    const [open, , close] = menu.template;
    expect([open.label, close.label]).toEqual(["Open Synchord", "Close the companion"]);
    open.click();
    expect(workbench.show).toHaveBeenCalledOnce();
    close.click();
    expect(window.hide).toHaveBeenCalledOnce();
    expect(host.send).toHaveBeenCalledWith("workbench", "companion-closed", null);
  });
  it("places the companion where its pet's drag has taken it, at its own size, and nothing without one", () => {
    const { manager } = setup();
    manager.dragCompanion(1, 5, -3);
    expect(runtime.windows).toHaveLength(0);
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    manager.dragCompanion(1, 12.4, -7.6);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 42, y: 32, width: 248, height: 360 });
    // The same drag is measured from where it began, not from wherever the
    // last step's rounding left the window.
    window.getPosition = () => [43, 31];
    manager.dragCompanion(1, 20, 10);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 50, y: 50, width: 248, height: 360 });
    // The next drag starts where the window is.
    manager.dragCompanion(2, 1, 1);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 44, y: 32, width: 248, height: 360 });
    expect(window.setPosition).not.toHaveBeenCalled();
  });
  /**
   * A video companion stands taller than a frame one. Her window grows
   * upwards from where she was put, so she does not jump when it does, and
   * is measured from there when she is next dragged.
   */
  it("sizes the companion around where its pet stands, keeps it on its screen, and drags it at that size", () => {
    const { manager } = setup();
    manager.layoutCompanion(300, 460);
    expect(runtime.windows).toHaveLength(0);
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    // A window opened after the pet asked is opened at that size.
    expect(window.options).toMatchObject({ width: 300, height: 460 });
    window.getBounds = () => ({ x: 100, y: 500, width: 300, height: 460 });
    manager.layoutCompanion(248, 360);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 126, y: 600, width: 248, height: 360 });
    window.getBounds = () => ({ x: 126, y: 600, width: 248, height: 360 });
    manager.layoutCompanion(248, 360);
    expect(window.setBounds).toHaveBeenCalledOnce();
    // Near the top of the screen she grows down instead of past it.
    window.getBounds = () => ({ x: 126, y: 40, width: 248, height: 360 });
    manager.layoutCompanion(320, 520);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 90, y: 0, width: 320, height: 520 });
    window.getPosition = () => [90, 0];
    manager.dragCompanion(1, 10, 10);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 100, y: 10, width: 320, height: 520 });
  });
  /**
   * A video companion's card opens beside her: her
   * window grows from its corner away from the card, and the screen's top no
   * longer pushes it, and her, down.
   */
  it("grows a video companion's window from the corner it names, and never pushes her down", () => {
    const { manager } = setup();
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    window.getBounds = () => ({ x: 1500, y: 40, width: 248, height: 420 });
    manager.layoutCompanion(500, 480, "bottom-right");
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 1248, y: -20, width: 500, height: 480 });
    window.getBounds = () => ({ x: 1248, y: -20, width: 500, height: 480 });
    manager.layoutCompanion(248, 420, "bottom-right");
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 1500, y: 40, width: 248, height: 420 });
    window.getBounds = () => ({ x: 100, y: 300, width: 248, height: 420 });
    manager.layoutCompanion(500, 420, "bottom-left");
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 100, y: 300, width: 500, height: 420 });
    window.getBounds = () => ({ x: 100, y: 300, width: 500, height: 420 });
    manager.layoutCompanion(248, 470, "bottom");
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 226, y: 250, width: 248, height: 470 });
    // Shrunk mid-drag (her card put away as she is picked up), the drag goes on from where the window is.
    window.getPosition = () => [100, 300];
    manager.dragCompanion(7, 0, 0);
    window.getBounds = () => ({ x: 100, y: 300, width: 500, height: 420 });
    manager.layoutCompanion(248, 420, "bottom-right");
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 352, y: 300, width: 248, height: 420 });
    manager.dragCompanion(7, 10, -5);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 362, y: 295, width: 248, height: 420 });
    // Where it stands, read without moving it.
    window.getBounds = () => ({ x: 100, y: 300, width: 500, height: 420 });
    window.setBounds.mockClear();
    expect(manager.companionPlace()).toEqual({ x: 100, y: 300, width: 500, height: 420, area: { x: 0, y: 0, width: 1920, height: 1040 } });
    expect(window.setBounds).not.toHaveBeenCalled();
  });
  it("moves the companion a step at a time within its screen's work area, and says where it stands", () => {
    const { manager } = setup();
    expect(manager.nudgeCompanion(5, 5)).toBeNull();
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    window.getBounds = () => ({ x: 100, y: 500, width: 248, height: 360 });
    const area = { x: 0, y: 0, width: 1920, height: 1040 };
    expect(manager.nudgeCompanion(12, -7)).toEqual({ x: 112, y: 493, width: 248, height: 360, area });
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: 112, y: 493, width: 248, height: 360 });
    // Past the floor or a side it stops at the edge; a step that moves nothing sets nothing.
    expect(manager.nudgeCompanion(-500, 900)).toMatchObject({ x: 0, y: 680 });
    window.getBounds = () => ({ x: 0, y: 680, width: 248, height: 360 });
    window.setBounds.mockClear();
    expect(manager.nudgeCompanion(-3, 4)).toMatchObject({ x: 0, y: 680 });
    expect(window.setBounds).not.toHaveBeenCalled();
  });
  it("places an acceptance run's companion off every screen, and keeps it there", () => {
    const { manager } = setup(true);
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    expect(window.options).toMatchObject({ x: -32000, y: -32000, webPreferences: { backgroundThrottling: false } });
    window.getBounds = () => ({ x: -32000, y: -32000, width: 248, height: 360 });
    manager.layoutCompanion(248, 480);
    expect(window.setBounds).toHaveBeenLastCalledWith({ x: -32000, y: -32120, width: 248, height: 480 });
    // Nor does it walk or fly there, or say where it stands.
    expect(manager.nudgeCompanion(10, 0)).toBeNull();
    expect(manager.companionPlace()).toBeNull();
  });
  /**
   * The space around a tall companion lets clicks through to what is behind
   * it, and the pointer's moves still reach the page, which is how it sees
   * the companion under the pointer again. Electron forwards no moves on
   * Linux: there a window letting clicks through would never take them back.
   */
  it("lets clicks through the companion with the pointer still forwarded, and takes them back", () => {
    const { manager } = setup();
    manager.companionPointerThrough(true);
    expect(runtime.windows).toHaveLength(0);
    manager.setCompanionVisible(true);
    const window = runtime.windows[0];
    manager.companionPointerThrough(true);
    expect(window.setIgnoreMouseEvents).toHaveBeenLastCalledWith(true, { forward: true });
    manager.companionPointerThrough(false);
    expect(window.setIgnoreMouseEvents).toHaveBeenLastCalledWith(false, undefined);
    const linux = setup(false, false);
    linux.manager.setCompanionVisible(true);
    linux.manager.companionPointerThrough(true);
    expect(runtime.windows[1].setIgnoreMouseEvents).not.toHaveBeenCalled();
  });
  it("brings the workbench back when the companion opens a conversation", () => {
    const { manager, host, workbench } = setup();
    manager.openSession("session-a");
    expect(workbench.show).toHaveBeenCalled();
    expect(host.send).toHaveBeenCalledWith("workbench", "companion-open-session", "session-a");
  });
});
describe("page ownership", () => {
  it("rejects lookalike origins, other surface pages and internal remote URLs", () => {
    expect(isSurfaceUrl("synchord://workbench/companion.html", "companion")).toBe(true);
    for (const url of ["synchord://workbench.evil/companion.html", "synchord://workbench/index.html", "file:///companion.html", "synchord://workbench/chat.html"]) expect(isSurfaceUrl(url, "companion")).toBe(false);
    for (const url of ["javascript:alert(1)", "file:///x", "synchord://workbench/index.html", "https://user:secret@example.test"]) expect(isWebUrl(url)).toBe(false);
  });

  it("sends a link's https to the person's browser and plain http to a page of the panel's", () => {
    expect(linkDestination("https://github.com/lkq9873/Synchord")).toBe("browser");
    expect(linkDestination("http://localhost:5173/")).toBe("panel");
    expect(linkDestination("HTTP://127.0.0.1:8000/docs")).toBe("panel");
    for (const url of ["file:///etc/passwd", "javascript:alert(1)", "vscode://file/x", "http://user:secret@localhost/"]) expect(linkDestination(url)).toBeUndefined();
  });
});
