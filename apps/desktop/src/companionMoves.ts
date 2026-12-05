import { beginning, type Playing, type Wanted } from "./clipDirector";
import type { ClipCompanion, HoldScene, LoopScene, OnceScene } from "./companionClips";

/**
 * What a companion does, as the settings page lists it, each row played on her picture once her clips are on this
 * computer: her four state loops (CompanionApp's `loopScene`), the two
 * reactions the end of a turn brings, the long task's moment (focused, after
 * companionReactions.ts's CHANGE_AFTER_MS) and the doze (DOZE_AFTER_SECONDS,
 * less at night). Being carried, walking, waving and the like are what the
 * person does to her, not what the Agents' work shows: not listed.
 */
export const COMPANION_MOVES = ["idle", "thinking", "working", "approval", "completed", "error", "agent", "doze"] as const satisfies readonly (LoopScene | OnceScene | HoldScene)[];

export type CompanionMove = typeof COMPANION_MOVES[number];

/** How one move is shown alone, start to end, by her director (clipDirector.ts). */
export interface MovePlan {
  move: CompanionMove;
  /** The part she begins with: the move's own, not a round of her idle loop first. */
  from: Playing;
  /** What is wanted while it plays. */
  wanted: Wanted;
  /** What is wanted once its first round has begun, so she leaves after that round. */
  after: Wanted;
}

/** A move shown alone, or undefined where she has no clip for it. */
export function movePlan(companion: ClipCompanion, move: CompanionMove, random: () => number = Math.random): MovePlan | undefined {
  const from = beginning(companion, move, random);
  if (!from) return undefined;
  const idle: Wanted = { base: "idle" };
  if (move === "agent" || move === "doze") return { move, from, wanted: { base: "idle", held: move }, after: idle };
  if (move === "completed" || move === "error") return { move, from, wanted: idle, after: idle };
  return { move, from, wanted: { base: move }, after: idle };
}

/**
 * What a part beginning means while a move is shown (`rounds`: how many of
 * its rounds have begun before this one). Its parts go on; its first round
 * lets her go, so she leaves after it the way she always does (a way out, a
 * change back); a part of anything else ends it, the move having ended on her
 * standing pose, where the picture takes over again. Her idle loop, which
 * nothing draws her out of, ends as its second round begins.
 */
export function partBegun(plan: MovePlan, rounds: number, playing: Playing): "on" | "release" | "end" {
  if (playing.scene !== plan.move) return "end";
  if (playing.part !== "hold" && playing.part !== "back") return "on";
  return rounds === 0 ? "release" : "end";
}
