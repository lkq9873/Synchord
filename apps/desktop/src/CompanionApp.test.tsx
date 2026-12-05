// @vitest-environment jsdom

import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import baseCss from "./styles.css?raw";

const mocks = vi.hoisted(() => ({
  applySkinPalette: vi.fn(),
  getMachineStatus: vi.fn(),
  listenCompanionStatus: vi.fn(),
  readDesktopSettings: vi.fn(),
  onMoved: vi.fn(),
  drag: vi.fn(),
  menu: vi.fn(),
  layout: vi.fn(),
  place: vi.fn(),
  open: vi.fn(),
  show: vi.fn(),
  reply: vi.fn(),
  answer: vi.fn(),
  dropFiles: vi.fn(),
}));

vi.mock("./rpc", () => ({
  companionOpenSession: mocks.open,
  companionShowWorkbench: mocks.show,
  systemIdleSeconds: vi.fn().mockResolvedValue(undefined),
  companionDrag: mocks.drag,
  companionNudge: vi.fn().mockResolvedValue(null),
  companionPlace: mocks.place,
  companionReply: mocks.reply,
  companionAnswerApproval: mocks.answer,
  companionDropFiles: mocks.dropFiles,
  companionMenu: mocks.menu,
  companionPointerThrough: vi.fn(),
  companionLayout: mocks.layout,
  getMachineStatus: mocks.getMachineStatus,
  listenCompanionMoved: mocks.onMoved,
  listenCompanionStatus: mocks.listenCompanionStatus,
}));
vi.mock("./desktopSettings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./desktopSettings")>()),
  readDesktopSettings: mocks.readDesktopSettings,
}));
vi.mock("./skinPackages", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./skinPackages")>()),
  applySkinPalette: mocks.applySkinPalette,
  skinById: () => ({ palettes: { dark: { accent: "dark" }, light: { accent: "light" } } }),
}));

import { CompanionApp } from "./CompanionApp";
import { CLIP_COMPANIONS, clipWidth } from "./companionClips";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import { EMPTY_MACHINE_STATUS } from "./machineStatus";

let dark = false;
let themeListener: ((event: MediaQueryListEvent) => void) | undefined;

beforeEach(() => {
  dark = false;
  themeListener = undefined;
  mocks.applySkinPalette.mockReset();
  mocks.getMachineStatus.mockReset().mockResolvedValue(EMPTY_MACHINE_STATUS);
  mocks.listenCompanionStatus.mockReset().mockResolvedValue(() => undefined);
  mocks.onMoved.mockReset().mockResolvedValue(() => undefined);
  mocks.readDesktopSettings.mockReset().mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, theme: "system" });
  mocks.place.mockReset().mockResolvedValue(null);
  vi.stubGlobal("matchMedia", vi.fn((query: string) => ({
    matches: query.includes("color-scheme") ? dark : false,
    addEventListener: (_name: string, listener: (event: MediaQueryListEvent) => void) => {
      if (query.includes("color-scheme")) themeListener = listener;
    },
    removeEventListener: vi.fn(),
  })));
});

afterEach(() => {
  vi.unstubAllGlobals();
  document.documentElement.removeAttribute("data-theme");
});

describe("CompanionApp", () => {
  it("follows system theme changes when the Desktop theme is System", async () => {
    render(<CompanionApp />);
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("light"));

    act(() => {
      dark = true;
      themeListener?.({ matches: true } as MediaQueryListEvent);
    });

    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("dark"));
  });

  it("unregisters a status listener that resolves after unmount", async () => {
    let resolveListen: ((stop: () => void) => void) | undefined;
    const stop = vi.fn();
    mocks.listenCompanionStatus.mockReturnValue(new Promise((resolve) => { resolveListen = resolve; }));
    const view = render(<CompanionApp />);
    view.unmount();

    resolveListen?.(stop);
    await waitFor(() => expect(stop).toHaveBeenCalledOnce());
  });

  /**
   * Reported from use after the move to Electron: the pet could not be
   * dragged. Only the small status pill above it was a native drag region;
   * the pet was left out of it so that its hover still animates.
   */
  it("drags its window by the pet, a frame at a time, and a press that barely moves is a click", () => {
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    mocks.drag.mockReset();
    const { container } = render(<CompanionApp />);
    const pet = container.querySelector<HTMLElement>(".companion-pet")!;
    fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 100, screenY: 100 });
    fireEvent.pointerMove(pet, { pointerId: 1, screenX: 101, screenY: 101 });
    expect(frames).toHaveLength(0);
    fireEvent.pointerMove(pet, { pointerId: 1, screenX: 110, screenY: 104 });
    fireEvent.pointerMove(pet, { pointerId: 1, screenX: 125, screenY: 100 });
    expect(pet.dataset.dragging).toBe("true");
    // Two moves in one frame reach the host as one, as the distance from
    // where the press began (reported from use: stepwise moves drifted).
    expect(frames).toHaveLength(1);
    act(() => frames[0](0));
    expect(mocks.drag).toHaveBeenCalledExactlyOnceWith(1, 25, 0);
    fireEvent.pointerMove(pet, { pointerId: 1, screenX: 130, screenY: 90 });
    fireEvent.pointerUp(pet, { pointerId: 1, screenX: 130, screenY: 90 });
    // What moved after the last frame is not lost when the pet is let go.
    expect(mocks.drag).toHaveBeenLastCalledWith(1, 30, -10);
    expect(pet.dataset.dragging).toBeUndefined();
    // A click on the pet moves nothing; the next drag has its own number.
    mocks.drag.mockReset();
    fireEvent.pointerDown(pet, { button: 0, pointerId: 2, screenX: 50, screenY: 50 });
    fireEvent.pointerUp(pet, { pointerId: 2, screenX: 51, screenY: 50 });
    expect(mocks.drag).not.toHaveBeenCalled();
    fireEvent.pointerDown(pet, { button: 0, pointerId: 3, screenX: 50, screenY: 50 });
    fireEvent.pointerMove(pet, { pointerId: 3, screenX: 40, screenY: 50 });
    fireEvent.pointerUp(pet, { pointerId: 3, screenX: 40, screenY: 50 });
    expect(mocks.drag).toHaveBeenLastCalledWith(3, -10, 0);
    vi.unstubAllGlobals();
  });

  it("opens its own menu on a right-click, in the reader's words, without dragging", () => {
    mocks.menu.mockReset();
    mocks.drag.mockReset();
    mocks.readDesktopSettings.mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, locale: "zh-Hans" });
    const { container } = render(<CompanionApp />);
    const pet = container.querySelector<HTMLElement>(".companion-pet")!;
    fireEvent.pointerDown(pet, { button: 2, pointerId: 1, screenX: 100, screenY: 100 });
    fireEvent.pointerMove(pet, { pointerId: 1, screenX: 140, screenY: 100 });
    const opened = fireEvent.contextMenu(pet);
    // The page's own menu stays shut; the host's opens.
    expect(opened).toBe(false);
    expect(mocks.menu).toHaveBeenCalledExactlyOnceWith("打开 Synchord", "关闭桌宠");
    expect(mocks.drag).not.toHaveBeenCalled();
  });

  /**
   * At the size setting's default a video companion is 300 pixels tall.
   * Where no clip can play (jsdom has no WebGL) her still stands in, and her
   * window is sized to what she and her labels take rather than left at the
   * size it opened at.
   */
  it("stands a video companion at the height her size gives, as her still where no clip plays, and sizes the window to her", () => {
    mocks.layout.mockReset();
    mocks.readDesktopSettings.mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "synchord", companionSize: 120 });
    const view = render(<CompanionApp />);
    const video = view.container.querySelector<HTMLElement>(".companion-video")!;
    expect([video.style.width, video.style.height]).toEqual([`${clipWidth(CLIP_COMPANIONS.synchord.idle.hold, 300)}px`, "300px"]);
    expect(video.querySelector("img")?.getAttribute("src")).toBe(CLIP_COMPANIONS.synchord.still);
    expect(video.dataset.playing).toBeUndefined();
    expect(view.container.querySelector(".companion-shell")?.getAttribute("data-kind")).toBe("clip");
    expect(mocks.layout).toHaveBeenCalledOnce();
    expect(mocks.layout).not.toHaveBeenCalledWith(248, 360);
    view.unmount();
  });

  /**
   * Synchord's seventeen clips: what plays is said on the element
   * (clipDirector.ts decides it; jsdom plays nothing, so no clip ever ends:
   * the wave a hover asks for waits for her round, CompanionApp.walk.test.tsx
   * plays it through).
   */
  it("plays Synchord's moments: her idle hold, a hover's wave left for the round's end, picked up at once as she is dragged", async () => {
    mocks.readDesktopSettings.mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "synchord" });
    mocks.getMachineStatus.mockResolvedValue({ ...EMPTY_MACHINE_STATUS, connection: "connected" });
    const view = render(<CompanionApp />);
    const video = () => view.container.querySelector<HTMLElement>(".companion-video")!;
    await waitFor(() => expect(view.container.querySelector(".companion-shell")?.getAttribute("data-state")).toBe("idle"));
    expect([video().dataset.scene, video().dataset.part]).toEqual(["idle", "hold"]);
    const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
    fireEvent.pointerEnter(pet);
    // The round in hand finishes first.
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect([video().dataset.scene, video().dataset.part]).toEqual(["idle", "hold"]);
    // A drag does not wait.
    fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 });
    fireEvent.pointerMove(pet, { pointerId: 1, screenX: 70, screenY: 40 });
    await waitFor(() => expect([video().dataset.scene, video().dataset.part]).toEqual(["lifted", "enter"]));
    view.unmount();
  });

  /**
   * The custom companion was removed. Settings that still name
   * her are read as Synchord's, and the window stands Synchord-chan: no empty
   * frame, no error.
   */
  it("stands Synchord-chan where the settings still name the removed custom companion", async () => {
    const actual = await vi.importActual<typeof import("./desktopSettings")>("./desktopSettings");
    localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "custom", companionOrder: ["custom", "muse"] }));
    mocks.readDesktopSettings.mockImplementation(() => actual.readDesktopSettings());
    try {
      const view = render(<CompanionApp />);
      expect(view.container.querySelector(".companion-shell")?.getAttribute("data-pet")).toBe("synchord");
      expect(view.container.querySelector(".companion-video img")?.getAttribute("src")).toBe(CLIP_COMPANIONS.synchord.still);
      view.unmount();
    } finally {
      localStorage.removeItem("synchord.desktop.settings.v11");
    }
  });
});

describe("the companion's labels get out of the way", () => {
  /**
   * Reported from use: the state pill above the sprite and the session caption
   * below it were always drawn, so a window meant to sit quietly on top of
   * everything carried two blocks of text at all times. They fade out and come
   * back on hover.
   *
   * The two exceptions are the reason the window exists. A pending approval and
   * a failure are what the companion is *for*; hiding either behind a hover
   * would make it decorative. This reads the stylesheet because the behaviour
   * is a cascade, and the thing worth holding is which states are excluded.
   */
  const css = baseCss;

  it("reads the stylesheet, so an empty match cannot pass", () => {
    expect(css).toContain(".companion-status-pill");
  });

  it("hides both labels until the pointer or focus arrives", () => {
    expect(css).toMatch(/:root \.companion-status-pill,\s*\n:root \.companion-caption \{ opacity: 0;/);
    expect(css).toContain(":root .companion-shell:hover .companion-caption");
    // A button nobody can see still has to be reachable by keyboard.
    expect(css).toContain(":root .companion-shell:focus-within .companion-caption");
  });

  it("never hides the states that need the user", () => {
    for (const state of ["approval", "error"]) {
      expect(
        css,
        `${state} is what the companion exists to surface, and it fades away`,
      ).toContain(`:root .companion-shell[data-state="${state}"] .companion-caption`);
    }
    // The pending-approval count is a badge of its own and is never faded.
    expect(css).toContain(":root .companion-alert { opacity: 1; }");
  });

  it("does not animate the fade when motion is reduced", () => {
    const reduced = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)", css.indexOf(":root .companion-alert")));
    expect(reduced).toContain(".companion-caption { transition: none; }");
  });
});

/** What it says over its head and its card. */
describe("the companion's own words", () => {
  const live = (state: string) => ({ connection: "connected", liveCount: 1, pendingApprovals: state === "approval" ? 1 : 0,
    sessions: [{ sessionId: "s1", agent: "codex", displayName: "Codex", title: "Fix the build", state }] });

  it("says over its head when a conversation starts waiting, and opens it from there", async () => {
    mocks.open.mockReset();
    let push: ((status: unknown) => void) | undefined;
    mocks.getMachineStatus.mockResolvedValue(live("thinking"));
    mocks.listenCompanionStatus.mockImplementation((listener) => { push = listener; return Promise.resolve(() => undefined); });
    const view = render(<CompanionApp />);
    await waitFor(() => expect(push).toBeDefined());
    await waitFor(() => expect(view.container.querySelector(".companion-shell")?.getAttribute("data-state")).toBe("thinking"));
    expect(view.container.querySelector(".companion-bubble")).toBeNull();
    act(() => push?.(live("approval")));
    const bubble = await waitFor(() => {
      const found = view.container.querySelector<HTMLButtonElement>(".companion-bubble-main");
      expect(found?.textContent).toContain("Codex is waiting for your approval");
      return found!;
    });
    expect(bubble.textContent).toContain("Fix the build");
    fireEvent.click(bubble);
    expect(mocks.open).toHaveBeenCalledWith("s1");
    expect(view.container.querySelector(".companion-bubble")).toBeNull();
    // A dot for the Agent at work, in its colour.
    expect(view.container.querySelector('.companion-badges .companion-dot[data-agent="codex"]')).not.toBeNull();
  });

  it("opens its card with a click, and a double click opens neither it nor Synchord", async () => {
    mocks.show.mockReset();
    mocks.getMachineStatus.mockResolvedValue(live("tool"));
    const view = render(<CompanionApp />);
    const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
    const click = () => { fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 }); fireEvent.pointerUp(pet, { pointerId: 1, screenX: 10, screenY: 10 }); };
    await waitFor(() => expect(view.container.querySelector(".companion-shell")?.getAttribute("data-state")).toBe("tool"));
    click();
    const card = await waitFor(() => { const found = view.container.querySelector(".companion-card"); expect(found).not.toBeNull(); return found!; });
    expect(card.textContent).toContain("Fix the build");
    expect(card.textContent).toContain("Codex · Tool · just now");
    click();
    await waitFor(() => expect(view.container.querySelector(".companion-card")).toBeNull());
    // A double click pokes her (CompanionApp.walk.test.tsx): no card, no Synchord.
    click(); click();
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 400)); });
    expect(view.container.querySelector(".companion-card")).toBeNull();
    expect(mocks.show).not.toHaveBeenCalled();
  });

  const waiting = (simple: boolean, approvalId = "a1") => ({ ...live("approval"), approvals: [{ sessionId: "s1", approvalId, title: "Run a command", detail: "npm test", options: [{ optionId: "allow", label: "Allow once" }, { optionId: "deny", label: "Deny" }], simple }] });
  async function shown(first: unknown) {
    let push: ((status: unknown) => void) | undefined;
    mocks.getMachineStatus.mockResolvedValue(first);
    mocks.listenCompanionStatus.mockImplementation((listener) => { push = listener; return Promise.resolve(() => undefined); });
    const view = render(<CompanionApp />);
    await waitFor(() => expect(push).toBeDefined());
    await waitFor(() => expect(view.container.querySelector(".companion-shell")?.getAttribute("data-state")).toBe((first as { sessions: { state: string }[] }).sessions[0].state));
    return { view, push: (status: unknown) => act(() => push?.(status)) };
  }

  it("shows an approval's call over its head, answers it there, and leaves one asking for more to Synchord", async () => {
    mocks.answer.mockReset();
    mocks.open.mockReset();
    const { view, push } = await shown(live("thinking"));
    push(waiting(true));
    const bubble = await waitFor(() => { const found = view.container.querySelector<HTMLElement>(".companion-bubble"); expect(found?.textContent).toContain("npm test"); return found!; });
    fireEvent.click(within(bubble).getByRole("button", { name: "Allow once" }));
    expect(mocks.answer).toHaveBeenCalledWith("s1", "a1", "allow");
    // More than the call: only the way to where all of it is shown.
    push(waiting(false, "a2"));
    await waitFor(() => expect(within(bubble).queryByRole("button", { name: "Allow once" })).toBeNull());
    fireEvent.click(within(bubble).getByRole("button", { name: "See it in Synchord" }));
    expect(mocks.open).toHaveBeenCalledWith("s1");
  });

  it("keeps an approval's choices off the companion when the person switched them off", async () => {
    localStorage.setItem("synchord.companion.behavior.v1", JSON.stringify({ actions: false }));
    try {
      const { view, push } = await shown(live("thinking"));
      push(waiting(true));
      const bubble = await waitFor(() => { const found = view.container.querySelector<HTMLElement>(".companion-bubble"); expect(found?.textContent).toContain("npm test"); return found!; });
      expect(within(bubble).queryByRole("button", { name: "Allow once" })).toBeNull();
      expect(within(bubble).getByRole("button", { name: "See it in Synchord" })).toBeTruthy();
    } finally {
      localStorage.removeItem("synchord.companion.behavior.v1");
    }
  });

  it("sends a line from its card, but not a command", async () => {
    mocks.reply.mockReset();
    const { view } = await shown(live("tool"));
    const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
    fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 });
    fireEvent.pointerUp(pet, { pointerId: 1, screenX: 10, screenY: 10 });
    const card = await waitFor(() => { const found = view.container.querySelector<HTMLElement>(".companion-card"); expect(found).not.toBeNull(); return found!; });
    fireEvent.click(within(card).getByRole("button", { name: "Reply" }));
    const line = within(card).getByRole("textbox", { name: "A line for Codex, Enter sends" });
    fireEvent.change(line, { target: { value: "/compact" } });
    fireEvent.submit(line.closest("form")!);
    expect(mocks.reply).not.toHaveBeenCalled();
    expect(card.textContent).toContain("Commands are typed in Synchord itself");
    fireEvent.change(line, { target: { value: "  also run the linter " } });
    fireEvent.submit(line.closest("form")!);
    expect(mocks.reply).toHaveBeenCalledWith("s1", "also run the linter");
    expect(within(card).getByRole("button", { name: "Sent" })).toBeTruthy();
  });

  it("takes files dropped on it for a conversation's composer, and says what it left out", async () => {
    mocks.dropFiles.mockReset();
    const { view } = await shown(live("tool"));
    const shell = view.container.querySelector<HTMLElement>(".companion-shell")!;
    const notes = new File(["hello"], "notes.txt", { type: "text/plain" });
    const big = new File([new Uint8Array(8 * 1024 * 1024 + 1)], "big.bin");
    fireEvent.dragOver(shell, { dataTransfer: { types: ["Files"] } });
    expect(shell.getAttribute("data-dropping")).toBe("true");
    fireEvent.drop(shell, { dataTransfer: { types: ["Files"], files: [notes, big] } });
    expect(shell.getAttribute("data-dropping")).toBeNull();
    await waitFor(() => expect(mocks.dropFiles).toHaveBeenCalledTimes(1));
    const [sessionId, files] = mocks.dropFiles.mock.calls[0];
    expect(sessionId).toBe("s1");
    expect(files.map((file: { name: string }) => file.name)).toEqual(["notes.txt"]);
    expect(new TextDecoder().decode(files[0].bytes)).toBe("hello");
    expect(view.container.querySelector(".companion-bubble")?.textContent).toContain("1 file was too many or over 8 MB");
  });

  it("says an allowance nearly used once it gets there, not what it was first shown", async () => {
    mocks.show.mockReset();
    const used = (usedPercent: number) => ({ ...live("tool"), allowances: [{ agent: "codex", displayName: "Codex", label: "5h", usedPercent }] });
    const { view, push } = await shown(used(85));
    expect(view.container.querySelector(".companion-bubble")).toBeNull();
    push(used(100));
    const bubble = await waitFor(() => { const found = view.container.querySelector<HTMLElement>(".companion-bubble-main"); expect(found?.textContent).toContain("Codex has used up its allowance"); return found!; });
    fireEvent.click(bubble);
    expect(mocks.show).toHaveBeenCalledTimes(1);
  });

  /** Her card is opened by a click alone, and goes beside her. */
  it("opens no card for the pointer resting on her", async () => {
    const { view } = await shown(live("tool"));
    vi.useFakeTimers();
    try {
      fireEvent.pointerEnter(view.container.querySelector(".companion-pet")!);
      act(() => vi.advanceTimersByTime(3000));
      expect(view.container.querySelector(".companion-card")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("puts her card beside her on the side of her screen with more room, keeps what she says over her head, and grows her window away from it", async () => {
    mocks.layout.mockReset();
    const area = { x: 0, y: 0, width: 1920, height: 1040 };
    mocks.place.mockResolvedValue({ x: 1500, y: 400, width: 248, height: 420, area });
    const used = (usedPercent: number) => ({ ...live("tool"), allowances: [{ agent: "codex", displayName: "Codex", label: "5h", usedPercent }] });
    const { view, push } = await shown(used(85));
    push(used(100));
    await waitFor(() => expect(view.container.querySelector(".companion-overlay .companion-bubble")).not.toBeNull());
    const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
    const click = () => { fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 }); fireEvent.pointerUp(pet, { pointerId: 1, screenX: 10, screenY: 10 }); };
    click();
    await waitFor(() => expect(view.container.querySelector('.companion-stage[data-side="left"] > .companion-aside > .companion-card')).not.toBeNull());
    expect(view.container.querySelector(".companion-overlay .companion-bubble")?.textContent).toContain("Codex has used up its allowance");
    expect(mocks.layout).toHaveBeenLastCalledWith(expect.any(Number), expect.any(Number), "bottom-right");
    // Closed, her window keeps that corner as it comes back to her own width.
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(view.container.querySelector(".companion-aside")).toBeNull());
    expect(mocks.layout).toHaveBeenLastCalledWith(expect.any(Number), expect.any(Number), "bottom-right");
    // By her screen's left edge it opens to her right.
    mocks.place.mockResolvedValue({ x: 100, y: 400, width: 248, height: 420, area });
    click();
    await waitFor(() => expect(view.container.querySelector('.companion-stage[data-side="right"] > .companion-aside > .companion-card')).not.toBeNull());
    expect(mocks.layout).toHaveBeenLastCalledWith(expect.any(Number), expect.any(Number), "bottom-left");
    // Picked up, she puts it away.
    fireEvent.pointerDown(pet, { button: 0, pointerId: 2, screenX: 10, screenY: 10 });
    fireEvent.pointerMove(pet, { pointerId: 2, screenX: 60, screenY: 30 });
    await waitFor(() => expect(view.container.querySelector(".companion-card")).toBeNull());
    fireEvent.pointerUp(pet, { pointerId: 2, screenX: 60, screenY: 30 });
  });

  it("says a line beside her where her head is too near her screen's top for it", async () => {
    // Her window's top a few pixels below the screen's: a line over her head would go past it.
    mocks.place.mockResolvedValue({ x: 1500, y: 2, width: 248, height: 420, area: { x: 0, y: 0, width: 1920, height: 1040 } });
    const used = (usedPercent: number) => ({ ...live("tool"), allowances: [{ agent: "codex", displayName: "Codex", label: "5h", usedPercent }] });
    const { view, push } = await shown(used(85));
    // jsdom lays nothing out: her labels measure nothing, so the room is the window's top alone.
    const shell = view.container.querySelector<HTMLElement>(".companion-shell")!;
    shell.getBoundingClientRect = () => ({ x: 0, y: 0, top: 0, left: 0, right: 248, bottom: 430, width: 248, height: 430, toJSON: () => ({}) });
    push(used(100));
    await waitFor(() => expect(view.container.querySelector('.companion-stage[data-side="left"] > .companion-aside[data-kind="line"] > .companion-bubble')).not.toBeNull());
    expect(view.container.querySelector(".companion-overlay .companion-bubble")).toBeNull();
  });

  it("stops saying an allowance after a few seconds while statuses keep coming", async () => {
    const used = (usedPercent: number, liveCount = 1) => ({ ...live("tool"), liveCount, allowances: [{ agent: "codex", displayName: "Codex", label: "5h", usedPercent }] });
    const { view, push } = await shown(used(85));
    vi.useFakeTimers();
    try {
      push(used(100));
      expect(view.container.querySelector(".companion-bubble")?.textContent).toContain("Codex has used up its allowance");
      // An Agent at work sends a status every moment; the line still goes.
      for (let second = 1; second <= 9; second += 1) {
        act(() => vi.advanceTimersByTime(1000));
        push(used(100, second + 1));
      }
      expect(view.container.querySelector(".companion-bubble")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("says today's tokens in its card, each Agent's by its own records", async () => {
    const { view } = await shown({ ...live("tool"), today: [{ agent: "codex", displayName: "Codex", tokens: 1_234_567, partial: false }, { agent: "claude", displayName: "Claude Code", tokens: 340_000, partial: true }] });
    const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
    fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 });
    fireEvent.pointerUp(pet, { pointerId: 1, screenX: 10, screenY: 10 });
    const card = await waitFor(() => { const found = view.container.querySelector<HTMLElement>(".companion-card"); expect(found).not.toBeNull(); return found!; });
    const today = within(card).getByRole("region", { name: "Tokens today" });
    expect(today.querySelector("header")?.textContent).toBe("Tokens today1.57M+ in all");
    expect(Array.from(today.querySelectorAll(".companion-today-row"), (row) => [row.textContent, row.getAttribute("title")])).toEqual([
      ["Codex1.23M", "Codex: 1,234,567 tokens"],
      ["Claude Code340K+", "Claude Code: 340,000 tokens (some records could not be read, so possibly more)"],
    ]);
  });

  it("gives no sum for one Agent's tokens today", async () => {
    const { view } = await shown({ ...live("tool"), today: [{ agent: "codex", displayName: "Codex", tokens: 52_000, partial: false }] });
    const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
    fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 });
    fireEvent.pointerUp(pet, { pointerId: 1, screenX: 10, screenY: 10 });
    const today = await waitFor(() => within(view.container).getByRole("region", { name: "Tokens today" }));
    expect(today.querySelector("header small")).toBeNull();
    expect(today.querySelector(".companion-today-row")?.textContent).toBe("Codex52K");
  });
});
