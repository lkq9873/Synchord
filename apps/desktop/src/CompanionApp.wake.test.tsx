// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

// Out of a doze: back at the computer she stretches;
// roused by a touch, a line or an Agent set to work she wakes, and what roused
// her follows, each after the doze's own way out. A line with no clip of its
// own she says (talk), and so a reply sent from her card. jsdom draws no
// video, so the player here ends each part when the test says.
const mocks = vi.hoisted(() => ({ idle: { seconds: 700 }, getMachineStatus: vi.fn(), listenCompanionStatus: vi.fn(), reply: vi.fn(), dropFiles: vi.fn() }));
const player = vi.hoisted(() => ({ plays: [] as Array<{ src: string; play: { loop: boolean; onEnded?: () => void } }> }));
vi.mock("./clipPlayer", () => ({
  playStackedClip: (_canvas: HTMLCanvasElement, clip: { src: string }, _onFrame: () => void, _onFailure: () => void, play: { loop: boolean }) => {
    player.plays.push({ src: clip.src, play });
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
  companionNudge: vi.fn().mockResolvedValue(null),
  companionPlace: vi.fn().mockResolvedValue(null),
  companionMenu: vi.fn(),
  companionLayout: vi.fn(),
  companionShowWorkbench: vi.fn(),
  companionReply: mocks.reply,
  companionDropFiles: mocks.dropFiles,
  companionAnswerApproval: vi.fn(),
  systemIdleSeconds: vi.fn(async () => mocks.idle.seconds),
  companionPointerThrough: vi.fn(),
  getMachineStatus: mocks.getMachineStatus,
  listenCompanionMoved: vi.fn(async () => () => undefined),
  listenCompanionStatus: mocks.listenCompanionStatus,
}));
vi.mock("./desktopSettings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./desktopSettings")>();
  return { ...actual, readDesktopSettings: () => ({ ...actual.DEFAULT_DESKTOP_SETTINGS, companionPet: "synchord" }) };
});
vi.mock("./skinPackages", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./skinPackages")>()),
  applySkinPalette: vi.fn(),
  skinById: () => ({ palettes: { dark: { accent: "dark" }, light: { accent: "light" } } }),
}));

import { CompanionApp } from "./CompanionApp";
import { CLIP_COMPANIONS } from "./companionClips";
import { EMPTY_MACHINE_STATUS } from "./machineStatus";

const her = CLIP_COMPANIONS.synchord;
const doze = her.held!.doze!;
const connected = { ...EMPTY_MACHINE_STATUS, connection: "connected" };
const live = (state: string) => ({ ...connected, liveCount: 1, pendingApprovals: 0, sessions: [{ sessionId: "s1", agent: "codex", displayName: "Codex", title: "A task", state }] });

let push: ((status: unknown) => void) | undefined;
beforeEach(() => {
  player.plays.length = 0;
  mocks.idle.seconds = 700;
  push = undefined;
  mocks.getMachineStatus.mockReset().mockResolvedValue(connected);
  mocks.listenCompanionStatus.mockReset().mockImplementation(async (listener: (status: unknown) => void) => { push = listener; return () => undefined; });
  mocks.reply.mockReset();
  mocks.dropFiles.mockReset();
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  document.elementFromPoint = () => null;
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
  // Midday: she dozes after ten minutes left alone (companionReactions.ts).
  vi.setSystemTime(new Date(2026, 9, 30, 12, 0, 0));
  // No walk of her own while these run.
  vi.spyOn(Math, "random").mockReturnValue(0.99);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const playing = () => player.plays.at(-1)?.src;
/** The part playing now comes to its end, and the next begins. */
async function end() {
  await act(async () => { player.plays.at(-1)!.play.onEnded?.(); await Promise.resolve(); });
}
async function pass(ms: number) {
  await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
}

/** She is shown with the computer left alone: her idle round finishes, and her doze's round plays. */
async function dozing() {
  const view = render(<CompanionApp />);
  await pass(0);
  expect(playing()).toBe(her.idle.hold.src);
  await end();
  expect(playing()).toBe(her.idle.exit.src);
  await end();
  expect(playing()).toBe(doze.enter.src);
  await end();
  expect(playing()).toBe(doze.hold.src);
  expect(view.container.querySelector(".companion-shell")?.getAttribute("data-dozing")).toBe("true");
  return view;
}

/** What plays next, part by part, as each ends. */
async function next(count: number) {
  const seen: Array<string | undefined> = [];
  for (let index = 0; index < count; index += 1) {
    await end();
    seen.push(playing());
  }
  return seen;
}

it("stretches once she is up from a doze because the person came back", async () => {
  const view = await dozing();
  mocks.idle.seconds = 3;
  await pass(30_000);
  expect(view.container.querySelector(".companion-shell")?.getAttribute("data-dozing")).toBeNull();
  // The doze's round finishes, then its way out, her stretch, her loop.
  expect(playing()).toBe(doze.hold.src);
  expect(await next(3)).toEqual([doze.exit.src, her.once!.stretch!.src, her.idle.enter.src]);
});

it("wakes when the pointer comes to her, then waves, and does not doze off again as it leaves", async () => {
  const view = await dozing();
  const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
  fireEvent.pointerEnter(pet);
  await pass(0);
  fireEvent.pointerLeave(pet);
  await pass(0);
  expect(await next(4)).toEqual([doze.exit.src, her.once!.wake!.src, her.once!.wave!.src, her.idle.enter.src]);
});

it("wakes for an Agent set to work, and goes on to her thinking loop", async () => {
  await dozing();
  await act(async () => { push!(live("thinking")); await Promise.resolve(); });
  expect(await next(3)).toEqual([doze.exit.src, her.once!.wake!.src, her.loops!.thinking!.enter.src]);
});

it("wakes for files brought to her, then takes them", async () => {
  const view = await dozing();
  const shell = view.container.querySelector<HTMLElement>(".companion-shell")!;
  fireEvent.dragOver(shell, { dataTransfer: { types: ["Files"] } });
  await pass(0);
  fireEvent.drop(shell, { dataTransfer: { types: ["Files"], files: [new File(["hello"], "notes.txt", { type: "text/plain" })] } });
  await pass(0);
  expect(await next(3)).toEqual([doze.exit.src, her.once!.wake!.src, her.once!.catch!.src]);
});

it("says what has no clip of its own: an allowance nearly used, files she could not take", async () => {
  mocks.idle.seconds = 5;
  const used = (usedPercent: number) => ({ ...connected, allowances: [{ agent: "codex", displayName: "Codex", label: "5h", usedPercent }] });
  mocks.getMachineStatus.mockResolvedValue(used(10));
  const view = render(<CompanionApp />);
  await pass(0);
  await act(async () => { push!(used(85)); await Promise.resolve(); });
  expect(view.container.querySelector(".companion-bubble")?.textContent).toContain("Codex");
  expect(await next(2)).toEqual([her.idle.exit.src, her.once!.talk!.src]);
  await end();
  const shell = view.container.querySelector<HTMLElement>(".companion-shell")!;
  fireEvent.dragOver(shell, { dataTransfer: { types: ["Files"] } });
  fireEvent.drop(shell, { dataTransfer: { types: ["Files"], files: [new File([new Uint8Array(8 * 1024 * 1024 + 1)], "big.bin")] } });
  await pass(0);
  expect(mocks.dropFiles).not.toHaveBeenCalled();
  expect(await next(3)).toEqual([her.idle.hold.src, her.idle.exit.src, her.once!.talk!.src]);
});

it("says the line the person sends from her card", async () => {
  mocks.idle.seconds = 5;
  mocks.getMachineStatus.mockResolvedValue(live("tool"));
  const view = render(<CompanionApp />);
  await pass(0);
  const pet = view.container.querySelector<HTMLElement>(".companion-pet")!;
  fireEvent.pointerDown(pet, { button: 0, pointerId: 1, screenX: 10, screenY: 10 });
  fireEvent.pointerUp(pet, { pointerId: 1, screenX: 10, screenY: 10 });
  await pass(300);
  const card = view.container.querySelector<HTMLElement>(".companion-card")!;
  fireEvent.click(within(card).getByRole("button", { name: "Reply" }));
  const line = within(card).getByRole("textbox", { name: "A line for Codex, Enter sends" });
  fireEvent.change(line, { target: { value: "also run the linter" } });
  fireEvent.submit(line.closest("form")!);
  expect(mocks.reply).toHaveBeenCalledWith("s1", "also run the linter");
  // Her first round, begun before the status came, finishes first.
  expect(await next(2)).toEqual([her.idle.exit.src, her.once!.talk!.src]);
});
