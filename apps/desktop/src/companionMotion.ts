import type { CompanionPlace } from "./desktopHostContract";

/**
 * How the companion moves on its own: thrown, it flies
 * on, falls and lands on the bottom of its screen's work area; left alone, a
 * frame companion walks a little now and then. Distances are screen pixels
 * and times milliseconds; the host keeps it inside the work area and says
 * where it stands after each step.
 */

/** Where the pointer was while the pet was dragged. */
export interface DragSample {
  t: number;
  x: number;
  y: number;
}

/** A release faster than this, in pixels a millisecond, throws the pet. */
export const THROW_SPEED = 0.6;
export const GRAVITY = 0.0035;
const AIR = 0.9985;
const BOUNCE = 0.35;
/** A throw never lasts longer than this, wherever it is. */
export const LONGEST_FLIGHT_MS = 5000;

export interface Flight {
  vx: number;
  vy: number;
}

/** The pointer's speed when it let go, over the last tenth of a second. */
export function releaseVelocity(samples: readonly DragSample[], at: number): Flight {
  const recent = samples.filter((sample) => at - sample.t <= 100);
  if (recent.length < 2) return { vx: 0, vy: 0 };
  const first = recent[0];
  const last = recent[recent.length - 1];
  const dt = Math.max(1, last.t - first.t);
  return { vx: (last.x - first.x) / dt, vy: (last.y - first.y) / dt };
}

export function isThrow(flight: Flight): boolean {
  return Math.hypot(flight.vx, flight.vy) >= THROW_SPEED;
}

/** One step of a flight: how far to move in `dt`, and the flight after it. */
export function flightStep(flight: Flight, dt: number): { dx: number; dy: number; flight: Flight } {
  const vx = flight.vx * Math.pow(AIR, dt);
  const vy = flight.vy + GRAVITY * dt;
  return { dx: vx * dt, dy: vy * dt, flight: { vx, vy } };
}

/** What the sides, the top and the floor of the work area do to a flight. */
export function collide(flight: Flight, place: CompanionPlace): { flight: Flight; landed: boolean } {
  const floor = place.area.y + place.area.height - place.height;
  const left = place.area.x;
  const right = place.area.x + place.area.width - place.width;
  let { vx, vy } = flight;
  if ((place.x <= left && vx < 0) || (place.x >= right && vx > 0)) vx = -vx * BOUNCE;
  if (place.y <= place.area.y && vy < 0) vy = 0;
  if (place.y >= floor && vy > 0) {
    // A hard landing bounces once or twice; a soft one stays.
    if (vy > 0.25) return { flight: { vx: vx * 0.6, vy: -vy * BOUNCE }, landed: false };
    return { flight: { vx: 0, vy: 0 }, landed: true };
  }
  return { flight: { vx, vy }, landed: false };
}

/** A walk's speed, in pixels a millisecond. */
export const WALK_SPEED = 0.055;

/**
 * Where a walk goes: towards the side with more room, a short way, never
 * past the edge. Nothing when there is no room either way.
 */
export function walkPlan(place: CompanionPlace, wanted: number): number {
  const leftRoom = place.x - place.area.x;
  const rightRoom = place.area.x + place.area.width - place.width - place.x;
  const room = Math.max(leftRoom, rightRoom);
  if (room < 20) return 0;
  const distance = Math.min(wanted, room);
  return leftRoom > rightRoom ? -distance : distance;
}
