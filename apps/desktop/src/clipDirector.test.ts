import { describe, expect, it } from "vitest";

import { direct, REACTION_FRESH_MS, type Playing, type Wanted } from "./clipDirector";
import type { ClipCompanion, CompanionClip, HeldClip } from "./companionClips";

const clip = (src: string): CompanionClip => ({ src, width: 8, height: 16 });
const held = (name: string, back = false): HeldClip => ({ enter: clip(`${name}-in`), hold: clip(name), ...(back ? { back: clip(`${name}-back`) } : {}), exit: clip(`${name}-out`) });
const companion: ClipCompanion = {
  still: "still",
  idle: held("idle"),
  loops: { thinking: held("thinking", true) },
  once: { wave: clip("wave"), poke: clip("poke"), land: clip("land"), wake: clip("wake") },
  held: { lifted: held("lift"), "walk-left": held("walk"), agent: { before: clip("transform"), ...held("agent", true), after: clip("revert") } },
};
const quiet: Wanted = { base: "idle" };
const step = (playing: Playing | undefined, wanted: Wanted, ended = false, played = 0, now = 1000) => direct(companion, playing, wanted, ended, played, now);
const srcOf = (result: { playing: Playing }) => result.playing.clip.src;
/** The part playing comes to its end. */
const end = (playing: Playing, wanted: Wanted, played = 0, now = 1000) => step(playing, wanted, true, played, now);

/**
 * Every clip begins past the person's art and ends on the model's drawing of
 * her standing pose, and every hand-over is there: she finishes the round in hand and plays on to her
 * loop's end before anything else begins.
 */
describe("what a video companion plays", () => {
  it("starts on her loop's hold, the pose her still shows, and holds it round after round", () => {
    const first = step(undefined, quiet).playing;
    expect([first.scene, first.part, first.clip.src]).toEqual(["idle", "hold", "idle"]);
    // Nothing changed: the same round goes on; at its end the next begins.
    expect(step(first, quiet).playing).toBe(first);
    const again = end(first, quiet).playing;
    expect([again.part, again.clip.src, again !== first]).toEqual(["hold", "idle", true]);
    // A state she has no loop for holds idle.
    expect(srcOf(step(undefined, { base: "working" }))).toBe("idle");
  });

  it("changes state at the end of a round, by way of her loop's end and the next loop's entry", () => {
    const idle = step(undefined, quiet).playing;
    const thinking: Wanted = { base: "thinking" };
    // Asked mid-round: the round finishes first.
    expect(step(idle, thinking).playing).toBe(idle);
    const out = end(idle, thinking).playing;
    expect([out.scene, out.part, out.clip.src]).toEqual(["idle", "exit", "idle-out"]);
    const into = end(out, thinking).playing;
    expect([into.scene, into.part, into.clip.src]).toEqual(["thinking", "enter", "thinking-in"]);
    const hold = end(into, thinking).playing;
    expect([hold.part, hold.clip.src]).toEqual(["hold", "thinking"]);
    // A loop that never comes back to itself goes there and back, and leaves after a forward round.
    const back = end(hold, thinking).playing;
    expect([back.part, back.clip.src]).toEqual(["back", "thinking-back"]);
    const forward = end(back, quiet).playing;
    expect([forward.part, forward.clip.src]).toEqual(["hold", "thinking"]);
    expect(srcOf(end(forward, quiet))).toBe("thinking-out");
  });

  it("holds a loop one round when called away while entering it, its entry and its way out not one motion", () => {
    const into = end(end(step(undefined, quiet).playing, { base: "thinking" }).playing, { base: "thinking" }).playing;
    expect(into.clip.src).toBe("thinking-in");
    const hold = end(into, quiet).playing;
    expect([hold.part, hold.clip.src]).toEqual(["hold", "thinking"]);
    expect(srcOf(end(hold, quiet))).toBe("thinking-out");
  });

  it("plays a reaction after her loop's way out, then her loop from its entry, and lets a stale or missing one go", () => {
    const idle = step(undefined, quiet).playing;
    const waved: Wanted = { ...quiet, reaction: { scene: "wave", id: 1, at: 900 } };
    expect(step(idle, waved).playing).toBe(idle);
    const out = end(idle, waved).playing;
    expect(out.clip.src).toBe("idle-out");
    const wave = end(out, waved);
    expect([srcOf(wave), wave.playing.part, wave.played]).toEqual(["wave", "once", 1]);
    // Once shown it is not shown again: her loop from its entry.
    const back = end(wave.playing, waved, 1);
    expect([srcOf(back), back.playing.part]).toEqual(["idle-in", "enter"]);
    expect(srcOf(end(back.playing, waved, 1))).toBe("idle");
    // Asked too long ago, or one she has no clip for: let go, counted as seen.
    const stale = end(out, { ...quiet, reaction: { scene: "poke", id: 2, at: 1000 - REACTION_FRESH_MS - 1 } }, 1);
    expect([stale.playing.scene, stale.playing.part, srcOf(stale), stale.played]).toEqual(["idle", "enter", "idle-in", 2]);
    expect(end(idle, { ...quiet, reaction: { scene: "talk", id: 3, at: 1000 } }, 2).playing.part).toBe("hold");
    // A reaction kept waiting by a round and a way out is still fresh enough.
    expect(REACTION_FRESH_MS).toBeGreaterThanOrEqual(5000);
  });

  it("plays the reaction a reaction brings as soon as it ends, before a moment wanted meanwhile", () => {
    // Woken from a doze by the pointer (CompanionApp): she wakes, then waves.
    const woken: Wanted = { ...quiet, reaction: { scene: "wake", id: 1, at: 1000, then: "wave" } };
    const out = end(step(undefined, woken).playing, woken).playing;
    expect(out.clip.src).toBe("idle-out");
    const wake = end(out, woken);
    expect([srcOf(wake), wake.played]).toEqual(["wake", 1]);
    const walking: Wanted = { ...woken, held: "walk-left" };
    const wave = end(wake.playing, walking, 1);
    expect([srcOf(wave), wave.playing.part, wave.played]).toEqual(["wave", "once", 1]);
    expect(srcOf(end(wave.playing, walking, 1))).toBe("walk-in");
    // One she has no clip for is let go: her loop from its entry.
    const lone: Wanted = { ...quiet, reaction: { scene: "wake", id: 2, at: 1000, then: "talk" } };
    const alone = end(end(step(undefined, lone).playing, lone).playing, lone);
    expect(srcOf(alone)).toBe("wake");
    expect(srcOf(end(alone.playing, lone, 2))).toBe("idle-in");
  });

  it("enters a held moment after her loop's way out, holds it while it lasts, and leaves it at a round's end", () => {
    const idle = step(undefined, quiet).playing;
    const walking: Wanted = { ...quiet, held: "walk-left" };
    const out = end(idle, walking).playing;
    expect(out.clip.src).toBe("idle-out");
    const turn = end(out, walking).playing;
    expect([turn.part, turn.clip.src]).toEqual(["enter", "walk-in"]);
    const walk = end(turn, walking).playing;
    expect([walk.part, walk.clip.src]).toEqual(["hold", "walk"]);
    expect(end(walk, walking).playing.clip.src).toBe("walk");
    // Over: the round in hand finishes, then the turn back, then her loop's entry.
    expect(step(walk, quiet).playing).toBe(walk);
    const back = end(walk, quiet).playing;
    expect(back.clip.src).toBe("walk-out");
    expect(srcOf(end(back, quiet))).toBe("idle-in");
    // Let go while still turning: the turn finishes, then she turns back.
    expect(end(turn, quiet).playing.clip.src).toBe("walk-out");
  });

  it("is picked up at once from anything, and put down by landing at once", () => {
    const idle = step(undefined, quiet).playing;
    const wave = end(end(idle, { ...quiet, reaction: { scene: "wave", id: 1, at: 1000 } }).playing, { ...quiet, reaction: { scene: "wave", id: 1, at: 1000 } }).playing;
    expect(wave.clip.src).toBe("wave");
    for (const from of [idle, wave]) expect(srcOf(step(from, { ...quiet, held: "lifted" }, false, 1))).toBe("lift-in");
    const carried = end(step(idle, { ...quiet, held: "lifted" }).playing, { ...quiet, held: "lifted" }).playing;
    expect(carried.clip.src).toBe("lift");
    // Thrown and landed: the landing plays at once, the carrying left where it was.
    const landed = step(carried, { ...quiet, reaction: { scene: "land", id: 4, at: 1000 } }, false, 1);
    expect([srcOf(landed), landed.played]).toEqual(["land", 4]);
    // Put down without a throw: the round finishes, then the way down.
    expect(step(carried, quiet).playing).toBe(carried);
    expect(srcOf(end(carried, quiet))).toBe("lift-out");
  });

  it("walks or dozes only once a reaction has ended", () => {
    const wave = end(end(step(undefined, quiet).playing, { ...quiet, reaction: { scene: "wave", id: 1, at: 1000 } }).playing, { ...quiet, reaction: { scene: "wave", id: 1, at: 1000 } }).playing;
    expect(step(wave, { ...quiet, held: "walk-left" }, false, 1).playing).toBe(wave);
    expect(srcOf(end(wave, { ...quiet, held: "walk-left" }, 1))).toBe("walk-in");
  });
});

/**
 * An AI 娘's Agent form for a long task: changed
 * into (18), its loop held round after round (19), changed back (20), each
 * hand-over on the pose the next begins from; done meanwhile, her reaction
 * waits for the change back.
 */
describe("her change into her Agent form", () => {
  it("changes into it, holds it as long as it is wanted, and changes back before anything else", () => {
    const changed: Wanted = { base: "working", held: "agent" };
    const idle = step(undefined, quiet).playing;
    const out = end(idle, changed).playing;
    expect([out.scene, out.part]).toEqual(["idle", "exit"]);
    const before = end(out, changed).playing;
    expect([before.scene, before.part, before.clip.src]).toEqual(["agent", "before", "transform"]);
    const into = end(before, changed).playing;
    expect([into.part, into.clip.src]).toEqual(["enter", "agent-in"]);
    const hold = end(into, changed).playing;
    expect([hold.part, hold.clip.src]).toEqual(["hold", "agent"]);
    // Held round after round while the task runs, there and back.
    expect(end(hold, changed).playing.part).toBe("back");
    // Done: out of the round, changed back, then her reaction though it was asked some seconds before.
    const done: Wanted = { base: "idle", reaction: { scene: "wave", id: 1, at: 1000 } };
    const leaving = end(hold, done, 0, 2000).playing;
    expect([leaving.part, leaving.clip.src]).toEqual(["exit", "agent-out"]);
    const after = end(leaving, done, 0, 3000).playing;
    expect([after.part, after.clip.src]).toEqual(["after", "revert"]);
    const reacted = end(after, done, 0, 1000 + REACTION_FRESH_MS + 4000);
    expect([reacted.playing.part, reacted.playing.clip.src, reacted.played]).toEqual(["once", "wave", 1]);
    expect(srcOf(end(reacted.playing, quiet, 1))).toBe("idle-in");
  });
});

/**
 * A moment with other versions (Synchord's long
 * task, conducting or an invisible piano, both): entered as one of them at
 * random, and that one held and left, whichever the next would be.
 */
describe("a held moment in more than one version", () => {
  const both: ClipCompanion = { ...companion, held: { ...companion.held, agent: held("conduct") }, alsoHeld: { agent: [held("piano")] } };
  const long: Wanted = { base: "working", held: "agent" };
  const enter = (random: number) => direct(both, direct(both, undefined, quiet, false, 0, 1000).playing, long, true, 0, 1000, () => random).playing;

  it("enters one of them at random and keeps it to its way out", () => {
    const out = enter(0.1);
    expect([out.scene, out.part]).toEqual(["idle", "exit"]);
    const conduct = direct(both, out, long, true, 0, 1000, () => 0.1).playing;
    const piano = direct(both, out, long, true, 0, 1000, () => 0.9).playing;
    expect([conduct.clip.src, piano.clip.src]).toEqual(["conduct-in", "piano-in"]);
    // Asked again with another draw on every hand-over, she stays in the one she entered.
    const hold = direct(both, piano, long, true, 0, 1000, () => 0.1).playing;
    const again = direct(both, hold, long, true, 0, 1000, () => 0.1).playing;
    const leaving = direct(both, again, quiet, true, 0, 1000, () => 0.1).playing;
    expect([hold.clip.src, again.clip.src, leaving.clip.src]).toEqual(["piano", "piano", "piano-out"]);
    expect(direct(both, leaving, quiet, true, 0, 1000, () => 0.1).playing.clip.src).toBe("idle-in");
  });
});
