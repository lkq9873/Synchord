// @vitest-environment jsdom

import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CompanionPlace } from "./desktopHostContract";

// Synchord's walk carries the window with her steps (CompanionVideo.tsx,
// companionClips.ts' Stride): only the frames she steps into move it, each
// her stride's length at the height she stands, the way she faces; her turns
// move nothing. jsdom draws no video, so the player here hands each part's
// frames over as the test plays them.
const mocks = vi.hoisted(() => ({ nudge: vi.fn(), readDesktopSettings: vi.fn(), getMachineStatus: vi.fn() }));
const player = vi.hoisted(() => ({
  plays: [] as Array<{ src: string; onFrame: () => void; play: { loop: boolean; onEnded?: () => void; onDrawn?: (mediaTime: number) => void } }>,
}));

vi.mock("./clipPlayer", () => ({
  playStackedClip: (_canvas: HTMLCanvasElement, clip: { src: string }, onFrame: () => void, _onFailure: () => void, play: { loop: boolean }) => {
    player.plays.push({ src: clip.src, onFrame, play });
    return { alphaAround: () => 1, stop: () => undefined };
  },
}));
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
import { CLIP_COMPANIONS, clipHeight } from "./companionClips";
import { WAVE_EVERY_MS } from "./companionReactions";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import { EMPTY_MACHINE_STATUS } from "./machineStatus";

const AREA = { x: 0, y: 0, width: 1400, height: 800 };
let place: CompanionPlace;

beforeEach(() => {
  player.plays.length = 0;
  place = { x: 900, y: 300, width: 240, height: 340, area: AREA };
  mocks.nudge.mockReset().mockImplementation(async (dx: number, dy: number) => {
    place = { ...place, x: Math.min(AREA.width - place.width, Math.max(0, place.x + dx)), y: place.y + dy };
    return place;
  });
  mocks.readDesktopSettings.mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "synchord" });
  mocks.getMachineStatus.mockResolvedValue(EMPTY_MACHINE_STATUS);
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  document.elementFromPoint = () => null;
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/** The part playing now draws its frames `from` to `to`, at its clip's own rate. */
async function draw(from: number, to: number) {
  const part = player.plays.at(-1)!;
  for (let frame = from; frame <= to; frame += 1) {
    await act(async () => { part.play.onDrawn?.(frame / 24); await Promise.resolve(); });
  }
}

/** The part playing now comes to its end, and the next begins. */
async function end() {
  await act(async () => { player.plays.at(-1)!.play.onEnded?.(); await Promise.resolve(); });
}

/**
 * Time passes until she sets off on a walk, which begins by asking where she
 * stands (a nudge of nothing); no further, as a walk her round has not let
 * begin within eight seconds is let go.
 */
async function untilWalkAsked() {
  for (let second = 0; second < 300 && !mocks.nudge.mock.calls.some(([dx, dy]) => dx === 0 && dy === 0); second += 1) {
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
  }
  await act(async () => { await Promise.resolve(); });
}

/** Her idle round finishes and she plays on to her loop's end, as anything else waits for (clipDirector.ts). */
async function idleRoundOut() {
  const idle = CLIP_COMPANIONS.synchord.idle;
  expect(player.plays.at(-1)!.src).toBe(idle.hold.src);
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.exit.src);
  await end();
}

it("carries the window with her steps, her stride's length a frame, and not while she turns", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
  // One round, and the first walk as soon as one may come.
  vi.spyOn(Math, "random").mockReturnValue(0);
  render(<CompanionApp />);
  await untilWalkAsked();
  const walk = CLIP_COMPANIONS.synchord.held!["walk-left"]!;
  const stride = walk.stride!;
  const step = stride.perFrame * clipHeight(DEFAULT_DESKTOP_SETTINGS.companionSize) / walk.enter.height;
  await idleRoundOut();
  // Towards the side with more room: she turns there first, and stands while she does.
  expect(player.plays.at(-1)!.src).toBe(walk.enter.src);
  await draw(0, stride.enterFrom);
  expect(place.x).toBe(900);
  // Then each frame she steps into carries her a stride's length to the left.
  await draw(stride.enterFrom + 1, stride.enterFrames - 1);
  expect(place.x).toBe(900 - Math.trunc((stride.enterFrames - 1 - stride.enterFrom) * step));
  await end();
  expect(player.plays.at(-1)!.src).toBe(walk.hold.src);
  await draw(0, stride.holdFrames - 1);
  // Her one round over, she turns back after it: her last steps carry her
  // still, the turn does not.
  await end();
  expect(player.plays.at(-1)!.src).toBe(walk.exit.src);
  await draw(0, stride.exitSteps - 1);
  const walked = 900 - place.x;
  // Whole pixels at a time, what is left of one kept for the next step.
  expect(Math.abs(walked - (stride.enterFrames - 1 - stride.enterFrom + stride.holdFrames + stride.exitSteps) * step)).toBeLessThan(1);
  await draw(stride.exitSteps, stride.exitSteps + 20);
  expect(900 - place.x).toBe(walked);
  // Standing again, she enters her idle loop.
  await end();
  expect(player.plays.at(-1)!.src).toBe(CLIP_COMPANIONS.synchord.idle.enter.src);
});

it("takes no more rounds than the room on her side holds, and stays where not one fits", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
  // Two rounds wanted; the left holds one.
  vi.spyOn(Math, "random").mockReturnValue(0.99);
  const walk = CLIP_COMPANIONS.synchord.held!["walk-left"]!;
  const stride = walk.stride!;
  const step = stride.perFrame * clipHeight(DEFAULT_DESKTOP_SETTINGS.companionSize) / walk.enter.height;
  const oneRound = Math.ceil((stride.enterFrames - 1 - stride.enterFrom + stride.holdFrames + stride.exitSteps) * step);
  place = { ...place, x: oneRound + 10, area: { ...AREA, width: oneRound * 2 + 250 } };
  const first = render(<CompanionApp />);
  await untilWalkAsked();
  await idleRoundOut();
  expect(player.plays.at(-1)!.src).toBe(walk.enter.src);
  await draw(0, stride.enterFrames - 1);
  await end();
  expect(player.plays.at(-1)!.src).toBe(walk.hold.src);
  await draw(0, stride.holdFrames - 1);
  // The one round that fits, then she turns back, just short of the edge.
  await end();
  expect(player.plays.at(-1)!.src).toBe(walk.exit.src);
  await draw(0, 58);
  expect(place.x).toBeGreaterThanOrEqual(0);
  expect(place.x).toBeLessThan(20);
  first.unmount();

  // Hemmed in on both sides: she does not set off at all.
  player.plays.length = 0;
  mocks.nudge.mockClear();
  place = { ...place, x: 60, area: { ...AREA, width: 360 } };
  render(<CompanionApp />);
  await act(async () => { await vi.advanceTimersByTimeAsync(200_000); });
  expect(player.plays.every((play) => play.src === CLIP_COMPANIONS.synchord.idle.hold.src)).toBe(true);
  expect(mocks.nudge.mock.calls.every(([dx]) => dx === 0)).toBe(true);
});

it("waves at the pointer resting on her once her round and its way out have played, then enters her loop again", async () => {
  mocks.getMachineStatus.mockResolvedValue({ ...EMPTY_MACHINE_STATUS, connection: "connected" });
  const view = render(<CompanionApp />);
  await act(async () => { await Promise.resolve(); });
  const idle = CLIP_COMPANIONS.synchord.idle;
  fireEvent.pointerEnter(view.container.querySelector(".companion-pet")!);
  // The round in hand goes on.
  expect(player.plays.at(-1)!.src).toBe(idle.hold.src);
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.exit.src);
  await end();
  expect(player.plays.at(-1)!.src).toBe(CLIP_COMPANIONS.synchord.once!.wave!.src);
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.enter.src);
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.hold.src);
  // The pointer back within half a minute: no second wave, her loop goes on.
  const pet = view.container.querySelector(".companion-pet")!;
  fireEvent.pointerLeave(pet);
  fireEvent.pointerEnter(pet);
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.hold.src);
  // Half a minute on, it waves again.
  fireEvent.pointerLeave(pet);
  const later = Date.now() + WAVE_EVERY_MS;
  const clock = vi.spyOn(Date, "now").mockReturnValue(later);
  fireEvent.pointerEnter(pet);
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.exit.src);
  clock.mockRestore();
});

it("is poked by a double click, after her round and its way out, and a single click opens her card without poking her", async () => {
  mocks.getMachineStatus.mockResolvedValue({ ...EMPTY_MACHINE_STATUS, connection: "connected" });
  const view = render(<CompanionApp />);
  await act(async () => { await Promise.resolve(); });
  const idle = CLIP_COMPANIONS.synchord.idle;
  const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
  const click = () => { fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 }); fireEvent.pointerUp(pet, { pointerId: 1, screenX: 10, screenY: 10 }); };
  // One click: her card, and her loop goes on.
  click();
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 400)); });
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.hold.src);
  // Two: poked, once her round and its way out have played.
  click(); click();
  await end();
  expect(player.plays.at(-1)!.src).toBe(idle.exit.src);
  await end();
  expect(player.plays.at(-1)!.src).toBe(CLIP_COMPANIONS.synchord.once!.poke!.src);
});
