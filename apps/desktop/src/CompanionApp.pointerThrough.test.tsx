// @vitest-environment jsdom

import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

// In a desktop host, the companion window lets clicks through wherever the
// companion is not under the pointer (CompanionApp).
const mocks = vi.hoisted(() => ({ through: vi.fn(), readDesktopSettings: vi.fn() }));

vi.mock("./desktopHost", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./desktopHost")>()),
  desktopHostKind: () => "electron",
}));
vi.mock("./rpc", () => ({
  companionOpenSession: vi.fn(),
  companionDrag: vi.fn(),
  companionNudge: vi.fn().mockResolvedValue(null),
  companionPlace: vi.fn().mockResolvedValue(null),
  companionMenu: vi.fn(),
  companionLayout: vi.fn(),
  companionShowWorkbench: vi.fn(),
  systemIdleSeconds: vi.fn().mockResolvedValue(undefined),
  companionPointerThrough: mocks.through,
  getMachineStatus: vi.fn(async () => EMPTY_MACHINE_STATUS),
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

let under: Element | null = null;
const frames: FrameRequestCallback[] = [];

beforeEach(() => {
  mocks.through.mockReset();
  frames.length = 0;
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  document.elementFromPoint = () => under;
});

afterEach(() => {
  // A companion left mounted would go on hearing the next test's pointer.
  cleanup();
  vi.unstubAllGlobals();
});

/** Her figure's box, which jsdom lays out as nothing: where neither her frame nor her still can be read, the box counts as her. */
function standing(container: HTMLElement) {
  const figure = container.querySelector<HTMLElement>(".companion-video")!;
  figure.getBoundingClientRect = () => ({ left: 0, top: 0, width: 191, height: 300, right: 191, bottom: 300, x: 0, y: 0, toJSON: () => undefined });
}

/** The pointer moves to (`x`, `y`) over `element`, and the next frame decides. */
function point(element: Element | null, x = 10, y = 10) {
  under = element;
  fireEvent.pointerMove(document, { clientX: x, clientY: y });
  act(() => frames.splice(0).forEach((frame) => frame(0)));
}

it("lets clicks through the empty window and takes them back over the companion or its labels", () => {
  mocks.readDesktopSettings.mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "synchord" });
  const { container } = render(<CompanionApp />);
  standing(container);
  point(container.querySelector(".companion-shell"));
  expect(mocks.through).toHaveBeenLastCalledWith(true);
  point(container.querySelector(".companion-caption strong"));
  expect(mocks.through).toHaveBeenLastCalledWith(false);
  point(container.querySelector(".companion-shell"));
  point(container.querySelector(".companion-pet"));
  expect(mocks.through.mock.calls).toEqual([[true], [false], [true], [false]]);
  expect(document.documentElement.dataset.pointerThrough).toBe("false");
  // The same answer is not sent twice.
  point(container.querySelector(".companion-status-pill"));
  expect(mocks.through).toHaveBeenCalledTimes(4);
});

it("keeps the window's clicks through a drag, wherever the pointer goes", () => {
  mocks.readDesktopSettings.mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "synchord" });
  const { container } = render(<CompanionApp />);
  standing(container);
  const pet = container.querySelector(".companion-pet")!;
  point(pet);
  expect(mocks.through).toHaveBeenLastCalledWith(false);
  fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 100, screenY: 100 });
  point(container.querySelector(".companion-shell"));
  expect(mocks.through).toHaveBeenCalledTimes(1);
  fireEvent.pointerUp(pet, { pointerId: 1, screenX: 100, screenY: 100 });
  point(container.querySelector(".companion-shell"));
  expect(mocks.through).toHaveBeenLastCalledWith(true);
});

/**
 * A video companion is mostly air around a figure. Where neither her frame
 * nor her still can be read (jsdom draws neither), her box counts as her;
 * a point clear of it lets clicks through even inside the pet's element.
 */
it("asks a video companion whether she is under the pointer", () => {
  mocks.readDesktopSettings.mockReturnValue({ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "synchord" });
  const { container } = render(<CompanionApp />);
  const figure = container.querySelector<HTMLElement>(".companion-video")!;
  figure.getBoundingClientRect = () => ({ left: 20, top: 30, width: 191, height: 300, right: 211, bottom: 330, x: 20, y: 30, toJSON: () => undefined });
  point(figure.querySelector("img"), 100, 200);
  expect(mocks.through).toHaveBeenLastCalledWith(false);
  point(container.querySelector(".companion-pet"), 260, 200);
  expect(mocks.through).toHaveBeenLastCalledWith(true);
});
