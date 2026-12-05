import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { AGENT_GLYPHS } from "../../desktop/src/agentGlyphs";
import { AgentWorkingMark, WORKING_MOTIONS, petalTurn } from "../src/ui/AgentWorkingMark";
import { runningLoops, simulateReducedMotion } from "./nativeFixture";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); simulateReducedMotion(false); });

async function show(agent: string) {
  if (root) await act(async () => root!.unmount());
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<AgentWorkingMark agent={agent} />));
}
const durations = () => [...runningLoops].map((loop) => loop.duration).sort((a, b) => a - b);

// A spinner turned for every Agent alike; each Agent's
// own mark moves instead, in its own colour, as on the desktop.
it.each([["claude", "#d97757", [1600, 8000]], ["antigravity", "#4285f4", [1500]], ["codex", undefined, [900]], ["grok", undefined, [1800]]] as const)(
  "%s moves its own mark while it works", async (agent, colour, loops) => {
    await show(agent);
    const paths = [...host.querySelectorAll("path")];
    expect(paths.map((path) => path.getAttribute("d"))).toEqual([...AGENT_GLYPHS[agent].paths]);
    if (colour) expect(new Set(paths.map((path) => path.getAttribute("fill")))).toEqual(new Set([colour]));
    expect(host.querySelector("[data-animated]")!.getAttribute("data-animated")).toBe("moving");
    expect(host.querySelector("[role=status]")).toBeNull();
    expect(durations()).toEqual(loops);
    await act(async () => root!.unmount()); root = undefined;
    expect(runningLoops.size).toBe(0);
  });

it("lights Muse Code's petals in turn, each drawn apart", async () => {
  await show("muse");
  const petals = [...host.querySelectorAll("[data-animated]")];
  expect(petals).toHaveLength(AGENT_GLYPHS.muse.paths.length);
  expect(petals.every((petal) => petal.getAttribute("data-animated") === "moving" && petal.querySelectorAll("path").length === 1)).toBe(true);
  expect(new Set([...host.querySelectorAll("path")].map((path) => path.getAttribute("fill")))).toEqual(new Set(["#6d5dfc"]));
  // One round carries all seven.
  expect(durations()).toEqual([1400]);
});

// The light should go round clockwise, as on the desktop.
it("lights Muse Code's petals clockwise", () => {
  const { paths, viewBox } = AGENT_GLYPHS.muse;
  const [, , width, height] = viewBox.split(" ").map(Number);
  // Each petal's start as an angle on the screen (y grows downwards, so a
  // growing angle turns clockwise), in the order the petals light.
  const angles = paths
    .map((path, index) => {
      const [x, y] = path.match(/-?\d*\.?\d+/g)!.slice(0, 2).map(Number);
      return { turn: petalTurn(index, paths.length), angle: Math.atan2(y - height / 2, x - width / 2) * 180 / Math.PI };
    })
    .sort((left, right) => left.turn - right.turn)
    .map((petal) => petal.angle);
  expect(new Set(paths.map((_, index) => petalTurn(index, paths.length))).size).toBe(paths.length);
  for (let at = 1; at < angles.length; at++) {
    const step = (angles[at] - angles[at - 1] + 360) % 360;
    expect(step).toBeGreaterThan(0);
    expect(step).toBeLessThan(180);
  }
});

it("keeps the spinner for an Agent it has no mark for", async () => {
  await show("some-acp-agent");
  expect(host.querySelector("[role=status]")).toBeTruthy();
  expect(host.querySelector("path")).toBeNull();
  expect(runningLoops.size).toBe(0);
});

it("stands still, whole, on a phone that asks for less motion", async () => {
  simulateReducedMotion(true);
  for (const agent of ["claude", "muse"]) {
    await show(agent);
    expect(host.querySelectorAll("path")).toHaveLength(AGENT_GLYPHS[agent as "claude" | "muse"].paths.length);
    expect([...host.querySelectorAll("[data-animated]")].every((view) => view.getAttribute("data-animated") === "still")).toBe(true);
    expect(runningLoops.size).toBe(0);
  }
  // And starts moving when the setting is turned back while it shows.
  await act(async () => simulateReducedMotion(false));
  expect(runningLoops.size).toBe(1);
});

// A motion that ended anywhere else would jump at its repeat: Codex's knot
// lies on itself every sixth of a turn, Antigravity's star every quarter.
it("ends each turn where the shape lies on itself", () => {
  expect(WORKING_MOTIONS.codex[0].rotate![1].at(-1)).toBe("60deg");
  expect(WORKING_MOTIONS.antigravity[0].rotate![1].at(-1)).toBe("90deg");
  expect(WORKING_MOTIONS.antigravity[0].scale![1].at(0)).toBe(WORKING_MOTIONS.antigravity[0].scale![1].at(-1));
  for (const agent of ["claude", "grok"] as const) expect(WORKING_MOTIONS[agent][0].rotate![1].at(-1)).toBe("360deg");
  expect(WORKING_MOTIONS.claude[1].scale![1].at(0)).toBe(WORKING_MOTIONS.claude[1].scale![1].at(-1));
});
