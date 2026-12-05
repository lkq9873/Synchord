import { describe, expect, it } from "vitest";

import { collide, flightStep, GRAVITY, isThrow, LONGEST_FLIGHT_MS, releaseVelocity, walkPlan, type Flight } from "./companionMotion";
import type { CompanionPlace } from "./desktopHostContract";

const AREA = { x: 0, y: 0, width: 1000, height: 800 };
const at = (x: number, y: number): CompanionPlace => ({ x, y, width: 248, height: 280, area: AREA });
const FLOOR = AREA.height - 280;

/** What the host does with a step: moves the window, kept inside the work area. */
function moved(place: CompanionPlace, dx: number, dy: number): CompanionPlace {
  return {
    ...place,
    x: Math.min(AREA.width - place.width, Math.max(AREA.x, place.x + dx)),
    y: Math.min(FLOOR, Math.max(AREA.y, place.y + dy)),
  };
}

/** A whole flight, sixteen milliseconds a step: where it ends and how long it took. */
function throwFrom(place: CompanionPlace, start: Flight): { place: CompanionPlace; ms: number; landed: boolean } {
  let flight = start;
  for (let ms = 0; ms <= LONGEST_FLIGHT_MS; ms += 16) {
    const hit = collide(flight, place);
    if (hit.landed) return { place, ms, landed: true };
    const step = flightStep(hit.flight, 16);
    flight = step.flight;
    place = moved(place, step.dx, step.dy);
  }
  return { place, ms: LONGEST_FLIGHT_MS, landed: false };
}

describe("how the companion moves on its own", () => {
  it("takes the pointer's speed over the last tenth of a second before it let go", () => {
    const samples = [{ t: 0, x: 0, y: 0 }, { t: 950, x: 100, y: 100 }, { t: 1000, x: 200, y: 90 }];
    expect(releaseVelocity(samples, 1000)).toEqual({ vx: 2, vy: -0.2 });
    // A pointer held still before the release puts the pet down.
    expect(releaseVelocity([{ t: 0, x: 0, y: 0 }, { t: 10, x: 300, y: 0 }], 500)).toEqual({ vx: 0, vy: 0 });
    expect(isThrow({ vx: 2, vy: -0.2 })).toBe(true);
    expect(isThrow({ vx: 0.3, vy: 0.3 })).toBe(false);
  });

  it("falls faster and drifts slower with each step", () => {
    const { flight, dx, dy } = flightStep({ vx: 1, vy: 0 }, 16);
    expect(flight.vy).toBeCloseTo(GRAVITY * 16);
    expect(flight.vx).toBeLessThan(1);
    expect(dx).toBeGreaterThan(0);
    expect(dy).toBeGreaterThan(0);
  });

  it("bounces off the sides, stops at the top, and lands softly on the floor", () => {
    expect(collide({ vx: -2, vy: 0 }, at(0, 100)).flight.vx).toBeGreaterThan(0);
    expect(collide({ vx: 2, vy: 0 }, at(AREA.width - 248, 100)).flight.vx).toBeLessThan(0);
    expect(collide({ vx: 0, vy: -1 }, at(300, 0)).flight.vy).toBe(0);
    const hard = collide({ vx: 1, vy: 1.2 }, at(300, FLOOR));
    expect(hard.landed).toBe(false);
    expect(hard.flight.vy).toBeLessThan(0);
    expect(collide({ vx: 1, vy: 0.1 }, at(300, FLOOR))).toEqual({ flight: { vx: 0, vy: 0 }, landed: true });
  });

  it("comes down on the floor of its screen, within it, well before the longest flight", () => {
    const right = throwFrom(at(400, 300), { vx: 2, vy: -0.2 });
    expect(right.landed).toBe(true);
    expect(right.place.y).toBe(FLOOR);
    expect(right.place.x).toBeGreaterThan(400);
    expect(right.ms).toBeLessThan(2000);
    // Thrown hard at a wall and up at the top, it still comes down inside.
    const wild = throwFrom(at(500, 200), { vx: -6, vy: -5 });
    expect(wild.landed).toBe(true);
    expect(wild.place.x).toBeGreaterThanOrEqual(0);
    expect(wild.place.y).toBe(FLOOR);
  });

  it("walks a short way towards the side with more room, never past the edge", () => {
    expect(walkPlan(at(100, FLOOR), 150)).toBe(150);
    expect(walkPlan(at(700, FLOOR), 150)).toBe(-150);
    expect(walkPlan({ ...at(0, FLOOR), area: { ...AREA, width: 300 } }, 150)).toBe(52);
    // No room either way: it stays.
    expect(walkPlan({ ...at(5, FLOOR), area: { ...AREA, width: 270 } }, 150)).toBe(0);
  });
});
