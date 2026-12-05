import type { ClipCompanion, CompanionClip, HeldClip, HoldScene, LoopScene, OnceScene } from "./companionClips";

/**
 * Which of a video companion's clips plays, and when the next one starts
 * (the Synchord companion's seventeen). Every clip begins just
 * past the person's own art and ends on the model's drawing of her standing
 * pose, and every hand-over happens there (a
 * switch in mid-pose snapped; rewinding to the art and dissolving both showed
 * the art's frames as a ghost):
 *
 * - Her state's loop (idle, thinking, working, approval) is entered, held
 *   round after round and left. Asked for something else, she finishes the
 *   round in hand, plays on to her loop's end, and the next clip begins; a
 *   loop still being entered is held one round first, its entry and its way
 *   out not being one motion.
 * - A reaction (a wave, a poke, done, an error…) plays once, then her loop
 *   from its entry; a newer one replaces one not yet begun, and one kept
 *   waiting too long is let go.
 * - Being carried, walking and dozing enter, hold and leave the same way. A
 *   hold whose motion never comes back to itself plays there and back
 *   (`back`): the round back is followed by one forward, which the way out
 *   continues. Being picked up starts at once, and landing ends it at once.
 * - An AI 娘's Agent form is held the same way, with a change
 *   into it before its entry and back after its way out (`before`, `after`);
 *   a reaction asked while she changes back is shown after it. A moment with
 *   other versions (`alsoHeld`; none since 2026-11-25) is entered as one of
 *   them, at random, and that one is played to its way out.
 * - A reaction may bring another, played as soon as it ends (`then`): woken
 *   from a doze by a line or a touch, she wakes, then plays what woke her
 *  .
 */
export type Part = "once" | "before" | "enter" | "hold" | "back" | "exit" | "after";

export interface Playing {
  scene: LoopScene | OnceScene | HoldScene;
  part: Part;
  /** Every part ends, and the director is asked again. */
  clip: CompanionClip;
  /** The version of a loop or held moment she is in, kept from its entry to its way out (`alsoHeld`). */
  held?: HeldClip;
  /** The reaction to play as soon as this one ends (`Reaction.then`). */
  then?: OnceScene;
}

export interface Reaction {
  scene: OnceScene;
  /** Counts up with each reaction asked for, so the same one can be asked twice. */
  id: number;
  at: number;
  /** Another reaction, played as soon as this one ends. */
  then?: OnceScene;
}

export interface Wanted {
  base: LoopScene;
  held?: HoldScene;
  reaction?: Reaction;
}

/** A reaction older than this when its turn would come is no longer about anything: her loop's round and its way out come first. */
export const REACTION_FRESH_MS = 6000;
/** A reaction asked as she changes back (a task done) waits for the change, which takes some seconds. */
const AFTER_CHANGE_FRESH_MS = 15_000;

const LOOPS: readonly string[] = ["idle", "thinking", "working", "approval"];
const isLoop = (scene: Playing["scene"]): scene is LoopScene => LOOPS.includes(scene);

function heldOf(companion: ClipCompanion, scene: LoopScene | HoldScene): HeldClip | undefined {
  if (isLoop(scene)) return scene === "idle" ? companion.idle : companion.loops?.[scene];
  return companion.held?.[scene];
}

/** Her state's loop, or idle where she has none for it. */
function baseOf(companion: ClipCompanion, wanted: Wanted): LoopScene {
  return wanted.base !== "idle" && companion.loops?.[wanted.base] ? wanted.base : "idle";
}

function partOf(scene: LoopScene | HoldScene, part: "before" | "enter" | "hold" | "back" | "exit" | "after", held: HeldClip): Playing {
  return { scene, part, clip: held[part]!, held };
}

/** A held moment as she enters it: one of its versions, at random. */
function versionOf(companion: ClipCompanion, scene: HoldScene, random: () => number): HeldClip | undefined {
  const first = companion.held?.[scene];
  if (!first) return undefined;
  const versions = [first, ...(companion.alsoHeld?.[scene] ?? [])];
  return versions[Math.min(versions.length - 1, Math.floor(random() * versions.length))];
}

/**
 * Where one of her moments begins when it is shown alone (the settings page
 * plays one at a time): a loop from its entry, a reaction whole,
 * a held moment from her change into it, else its entry, in one of its
 * versions. Undefined where she has no clip for it.
 */
export function beginning(companion: ClipCompanion, scene: LoopScene | OnceScene | HoldScene, random: () => number = Math.random): Playing | undefined {
  if (isLoop(scene)) {
    const held = heldOf(companion, scene);
    return held && partOf(scene, "enter", held);
  }
  const once = companion.once?.[scene as OnceScene];
  if (once) return { scene, part: "once", clip: once };
  const held = versionOf(companion, scene as HoldScene, random);
  return held && partOf(scene as HoldScene, held.before ? "before" : "enter", held);
}

/** A reaction waiting its turn: asked, not shown yet, still fresh, and one she has a clip for. */
function waiting(companion: ClipCompanion, wanted: Wanted, played: number, now: number): Reaction | undefined {
  const reaction = wanted.reaction;
  return reaction && reaction.id !== played && companion.once?.[reaction.scene] && now - reaction.at <= REACTION_FRESH_MS ? reaction : undefined;
}

/**
 * What plays next. `ended` says the clip playing has just come to its end;
 * `played` is the last reaction already shown. The answer is the clip to
 * play, the same object when nothing changes, and the reaction it shows, if
 * it starts one.
 */
export function direct(companion: ClipCompanion, playing: Playing | undefined, wanted: Wanted, ended: boolean, played: number, now: number, random: () => number = Math.random): { playing: Playing; played: number } {
  const keep = { playing: playing as Playing, played };
  const base = baseOf(companion, wanted);
  // Being picked up does not wait.
  const lifted = companion.held?.lifted;
  if (wanted.held === "lifted" && lifted && playing?.scene !== "lifted") return { playing: partOf("lifted", "enter", lifted), played };
  // At first, her loop's hold: what her still shows.
  if (!playing) return { playing: partOf(base, "hold", heldOf(companion, base)!), played };
  const reaction = waiting(companion, wanted, played, now);
  // Landing ends being carried at once.
  if (playing.scene === "lifted" && wanted.held !== "lifted" && reaction?.scene === "land") return { playing: { scene: "land", part: "once", clip: companion.once!.land! }, played: reaction.id };
  if (!ended) return keep;
  const then = playing.part === "once" && playing.then ? companion.once?.[playing.then] : undefined;
  if (then) return { playing: { scene: playing.then!, part: "once", clip: then }, played };
  if (playing.part === "once" || playing.part === "after") return next(companion, wanted, played, now, base, random, playing.part === "after" ? AFTER_CHANGE_FRESH_MS : REACTION_FRESH_MS);
  const scene = playing.scene as LoopScene | HoldScene;
  const held = playing.held ?? heldOf(companion, scene)!;
  if (playing.part === "exit") return held.after ? { playing: partOf(scene, "after", held), played } : next(companion, wanted, played, now, base, random);
  // Changed into it, she enters it.
  if (playing.part === "before") return { playing: partOf(scene, "enter", held), played };
  // The round back is always followed by one forward, where the way out begins.
  if (playing.part === "back") return { playing: partOf(scene, "hold", held), played };
  const stays = isLoop(scene) ? scene === base && !wanted.held && !reaction : wanted.held === scene;
  if (stays || (playing.part === "enter" && isLoop(scene))) {
    return { playing: playing.part === "hold" && held.back ? partOf(scene, "back", held) : partOf(scene, "hold", held), played };
  }
  return { playing: partOf(scene, "exit", held), played };
}

/** After a reaction or a way out: a moment wanted, else a reaction waiting, else her loop from its entry. */
function next(companion: ClipCompanion, wanted: Wanted, played: number, now: number, base: LoopScene, random: () => number, fresh = REACTION_FRESH_MS): { playing: Playing; played: number } {
  const held = wanted.held && versionOf(companion, wanted.held, random);
  if (wanted.held && held) return { playing: partOf(wanted.held, held.before ? "before" : "enter", held), played };
  const reaction = wanted.reaction;
  if (reaction && reaction.id !== played) {
    const clip = companion.once?.[reaction.scene];
    if (clip && now - reaction.at <= fresh) return { playing: { scene: reaction.scene, part: "once", clip, ...(reaction.then ? { then: reaction.then } : {}) }, played: reaction.id };
    played = reaction.id;
  }
  return { playing: partOf(base, "enter", heldOf(companion, base)!), played };
}
