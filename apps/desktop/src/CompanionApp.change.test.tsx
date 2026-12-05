// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

// An AI character changes into her Agent form once a task has run two
// minutes, stays so to its end, and changes back before she shows it done
// (clipDirector.ts keeps the order). GPT's set had
// the only change (即梦's 18-20) until her Seedance set (shipped
// without it), so here she is given one of the test's
// own, and a working loop played forward, as her set's are. jsdom draws no
// video, so the player here ends each part when the test says.
const mocks = vi.hoisted(() => ({ getMachineStatus: vi.fn(), listenCompanionStatus: vi.fn() }));
const player = vi.hoisted(() => ({ plays: [] as Array<{ src: string; play: { loop: boolean; onEnded?: () => void } }> }));
vi.mock("./clipPlayer", () => ({
  playStackedClip: (_canvas: HTMLCanvasElement, clip: { src: string }, _onFrame: () => void, _onFailure: () => void, play: { loop: boolean }) => {
    player.plays.push({ src: clip.src, play });
    return { alphaAround: () => 1, stop: () => undefined };
  },
}));
// Her set is here, downloaded (companionPacks.ts).
vi.mock("./companionPack", () => ({ useCompanionPack: () => ({ pet: "gpt", state: "ready", bytes: 1, received: 1 }), megabytes: () => "1 MB" }));
vi.mock("./desktopHost", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./desktopHost")>()),
  desktopHostKind: () => "electron",
}));
vi.mock("./rpc", () => ({
  companionOpenSession: vi.fn(),
  companionDrag: vi.fn(),
  companionNudge: vi.fn(),
  companionPlace: vi.fn().mockResolvedValue(null),
  companionMenu: vi.fn(),
  companionLayout: vi.fn(),
  companionShowWorkbench: vi.fn(),
  systemIdleSeconds: vi.fn().mockResolvedValue(5),
  companionPointerThrough: vi.fn(),
  getMachineStatus: mocks.getMachineStatus,
  listenCompanionMoved: vi.fn(async () => () => undefined),
  listenCompanionStatus: mocks.listenCompanionStatus,
}));
vi.mock("./desktopSettings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./desktopSettings")>();
  return { ...actual, readDesktopSettings: () => ({ ...actual.DEFAULT_DESKTOP_SETTINGS, companionPet: "gpt" }) };
});
vi.mock("./companionClips", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./companionClips")>();
  const clip = (name: string) => ({ src: `test-change/${name}.webm`, width: 592, height: 1000 });
  const gpt = actual.CLIP_COMPANIONS.gpt;
  return {
    ...actual,
    CLIP_COMPANIONS: {
      ...actual.CLIP_COMPANIONS,
      gpt: {
        ...gpt,
        loops: { ...gpt.loops, working: { enter: clip("working-enter"), hold: clip("working-hold"), exit: clip("working-exit") } },
        held: { ...gpt.held, agent: { before: clip("transform"), enter: clip("agent-enter"), hold: clip("agent-hold"), exit: clip("agent-exit"), after: clip("revert") } },
      },
    },
  };
});
vi.mock("./skinPackages", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./skinPackages")>()),
  applySkinPalette: vi.fn(),
  skinById: () => ({ palettes: { dark: { accent: "dark" }, light: { accent: "light" } } }),
}));

import { CompanionApp } from "./CompanionApp";
import { CLIP_COMPANIONS } from "./companionClips";
import { EMPTY_MACHINE_STATUS } from "./machineStatus";

const live = (state: string) => ({ ...EMPTY_MACHINE_STATUS, connection: "connected", liveCount: state === "completed" ? 0 : 1, pendingApprovals: 0,
  sessions: [{ sessionId: "s1", agent: "codex", displayName: "Codex", title: "A long task", state }] });

beforeEach(() => {
  player.plays.length = 0;
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  document.elementFromPoint = () => null;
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

it("changes into her Agent form two minutes into a task, keeps it to the task's end, and changes back before showing it done", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
  // No walk of her own while this runs.
  vi.spyOn(Math, "random").mockReturnValue(0.99);
  let push: ((status: unknown) => void) | undefined;
  mocks.getMachineStatus.mockResolvedValue(live("tool"));
  mocks.listenCompanionStatus.mockImplementation((listener) => { push = listener; return Promise.resolve(() => undefined); });
  render(<CompanionApp />);
  await pass(100);
  const gpt = CLIP_COMPANIONS.gpt;
  const working = gpt.loops!.working!;
  const agent = gpt.held!.agent!;
  // At work, her working loop, round after round.
  for (let part = 0; part < 6 && playing() !== working.hold.src; part += 1) await end();
  expect(playing()).toBe(working.hold.src);
  await pass(60_000);
  await end();
  expect(playing()).toBe(working.hold.src);
  // Two minutes in: her round played out to its way out, she changes and holds her Agent form.
  await pass(61_000);
  await end();
  expect(playing()).toBe(working.exit.src);
  await end();
  expect(playing()).toBe(agent.before!.src);
  await end();
  expect(playing()).toBe(agent.enter.src);
  await end();
  expect(playing()).toBe(agent.hold.src);
  await end();
  expect(playing()).toBe(agent.hold.src);
  // The task done: her round played out, she changes back, then shows it done.
  act(() => push?.(live("completed")));
  await end();
  expect(playing()).toBe(agent.exit.src);
  await end();
  expect(playing()).toBe(agent.after!.src);
  await end();
  expect(playing()).toBe(gpt.once!.completed!.src);
  await end();
  expect(playing()).toBe(gpt.idle.enter.src);
});

it("does not change for a short task", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
  vi.spyOn(Math, "random").mockReturnValue(0.99);
  let push: ((status: unknown) => void) | undefined;
  mocks.getMachineStatus.mockResolvedValue(live("thinking"));
  mocks.listenCompanionStatus.mockImplementation((listener) => { push = listener; return Promise.resolve(() => undefined); });
  render(<CompanionApp />);
  await pass(100);
  const gpt = CLIP_COMPANIONS.gpt;
  const thinking = gpt.loops!.thinking!;
  for (let part = 0; part < 6 && playing() !== thinking.hold.src; part += 1) await end();
  expect(playing()).toBe(thinking.hold.src);
  await pass(30_000);
  act(() => push?.(live("completed")));
  for (let part = 0; part < 6 && playing() !== gpt.once!.completed!.src; part += 1) {
    expect(playing()).not.toBe(gpt.held!.agent!.before!.src);
    await end();
  }
  expect(playing()).toBe(gpt.once!.completed!.src);
  // Long after, still no change: the task is over.
  await pass(5 * 60_000);
  expect(player.plays.some((play) => play.src === gpt.held!.agent!.before!.src)).toBe(false);
});
