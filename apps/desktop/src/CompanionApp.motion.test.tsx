// @vitest-environment jsdom

import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CompanionPlace } from "./desktopHostContract";

// Thrown, the companion flies on and lands (companionMotion.ts); left alone,
// she walks a little now and then. The host moves her window.
const mocks = vi.hoisted(() => ({ nudge: vi.fn(), readDesktopSettings: vi.fn(), getMachineStatus: vi.fn() }));

vi.mock("./desktopHost", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./desktopHost")>()),
  desktopHostKind: () => "electron",
}));
vi.mock("./rpc", () => ({
  companionOpenSession: vi.fn(),
  companionDrag: vi.fn(),
  companionNudge: mocks.nudge,
  companionPlace: vi.fn().mockResolvedValue(null),
  companionMenu: vi.fn(),
  companionLayout: vi.fn(),
  companionShowWorkbench: vi.fn(),
  systemIdleSeconds: vi.fn().mockResolvedValue(5),
  companionPointerThrough: vi.fn(),
  getMachineStatus: mocks.getMachineStatus,
  listenCompanionMoved: vi.fn(async () => () => undefined),
  listenCompanionStatus: vi.fn(async () => () => undefined),
}));
vi.mock("./desktopSettings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./desktopSettings")>()),
  readDesktopSettings: mocks.readDesktopSettings,
}));
vi.mock("./skinPackages", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./skinPackages")>()),
  applySkinPalette: vi.fn(),
  skinById: () => ({ palettes: { dark: { accent: "dark" }, light: { accent: "light" } } }),
}));

import { CompanionApp } from "./CompanionApp";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import { EMPTY_MACHINE_STATUS } from "./machineStatus";

const AREA = { x: 0, y: 0, width: 1000, height: 800 };
const FLOOR = AREA.height - 280;
let place: CompanionPlace;
let clock = 0;
const frames: FrameRequestCallback[] = [];

beforeEach(() => {
  clock = 0;
  frames.length = 0;
  place = { x: 400, y: 300, width: 248, height: 280, area: AREA };
  // As the host does: moved by whole pixels, kept inside the work area.
  mocks.nudge.mockReset().mockImplementation(async (dx: number, dy: number) => {
    place = { ...place, x: Math.min(AREA.width - place.width, Math.max(0, place.x + dx)), y: Math.min(FLOOR, Math.max(0, place.y + dy)) };
    return place;
  });
  mocks.readDesktopSettings.mockReturnValue(DEFAULT_DESKTOP_SETTINGS);
  mocks.getMachineStatus.mockResolvedValue(EMPTY_MACHINE_STATUS);
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  // What lets clicks through asks what is under the pointer; nothing is, here.
  document.elementFromPoint = () => null;
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/** Sixteen milliseconds pass and the frames waiting for them run. */
async function nextFrame() {
  await act(async () => {
    clock += 16;
    frames.splice(0).forEach((frame) => frame(clock));
    // The host's answer, and the step after it, arrive as promises.
    for (let tick = 0; tick < 10; tick += 1) await Promise.resolve();
  });
}

it("flies on when thrown, falls, and lands on the floor of its screen", async () => {
  const { container } = render(<CompanionApp />);
  const shell = container.querySelector(".companion-shell")!;
  const pet = container.querySelector(".companion-pet")!;
  fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 100, screenY: 100 });
  clock = 10;
  fireEvent.pointerMove(pet, { pointerId: 1, screenX: 120, screenY: 100 });
  clock = 20;
  fireEvent.pointerMove(pet, { pointerId: 1, screenX: 140, screenY: 98 });
  clock = 30;
  fireEvent.pointerUp(pet, { pointerId: 1, screenX: 160, screenY: 96 });
  for (let step = 0; step < 200 && !shell.hasAttribute("data-landed"); step += 1) await nextFrame();
  expect(shell.getAttribute("data-landed")).toBe("true");
  expect(place.y).toBe(FLOOR);
  expect(place.x).toBeGreaterThan(450);
  // Landed, it moves no more.
  const calls = mocks.nudge.mock.calls.length;
  for (let step = 0; step < 5; step += 1) await nextFrame();
  expect(mocks.nudge).toHaveBeenCalledTimes(calls);
});

it("is put down, not thrown, when the pointer stopped before letting go", async () => {
  const { container } = render(<CompanionApp />);
  const pet = container.querySelector(".companion-pet")!;
  fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 100, screenY: 100 });
  clock = 10;
  fireEvent.pointerMove(pet, { pointerId: 1, screenX: 160, screenY: 100 });
  clock = 400;
  fireEvent.pointerUp(pet, { pointerId: 1, screenX: 160, screenY: 100 });
  await nextFrame();
  expect(mocks.nudge).not.toHaveBeenCalled();
});

it("walks only when left alone, not while an Agent works, and only once she has turned", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
  vi.spyOn(Math, "random").mockReturnValue(0);
  mocks.getMachineStatus.mockResolvedValue({ connection: "connected", liveCount: 1, pendingApprovals: 0,
    sessions: [{ sessionId: "s1", agent: "codex", displayName: "Codex", title: "Fix the build", state: "tool" }] });
  const busy = render(<CompanionApp />);
  // Its status arrives first: an act renders what changed only as it ends.
  await act(async () => { await Promise.resolve(); });
  await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
  expect(mocks.nudge).not.toHaveBeenCalled();
  busy.unmount();

  // Synchord turns before the window goes (her walking part starts it);
  // jsdom plays no clip, so she asks where she stands, never steps, and the
  // walk is let go.
  mocks.getMachineStatus.mockResolvedValue(EMPTY_MACHINE_STATUS);
  render(<CompanionApp />);
  await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
  expect(mocks.nudge).toHaveBeenCalled();
  expect(mocks.nudge.mock.calls.every(([dx, dy]) => dx === 0 && dy === 0)).toBe(true);
});
