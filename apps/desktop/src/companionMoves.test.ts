import { describe, expect, it } from "vitest";

import { direct, type Playing, type Wanted } from "./clipDirector";
import { CLIP_COMPANIONS, type ClipPet } from "./companionClips";
import { COMPANION_MOVES, movePlan, partBegun, type CompanionMove } from "./companionMoves";

/**
 * One move shown alone, as the settings page plays it: her director told
 * each part has ended, the preview told each part beginning, until it ends.
 * The parts it played, in order.
 */
function shown(pet: ClipPet, move: CompanionMove): string[] {
  const companion = CLIP_COMPANIONS[pet];
  const plan = movePlan(companion, move, () => 0)!;
  let wanted: Wanted = plan.wanted;
  let playing: Playing = plan.from;
  let rounds = 0;
  const parts = [`${playing.scene} ${playing.part}`];
  for (let step = 0; step < 20; step += 1) {
    const next = direct(companion, playing, wanted, true, 0, 0).playing;
    const begun = partBegun(plan, rounds, next);
    if (next.scene === plan.move && (next.part === "hold" || next.part === "back")) rounds += 1;
    if (begun === "end") return parts;
    if (begun === "release") wanted = plan.after;
    parts.push(`${next.scene} ${next.part}`);
    playing = next;
  }
  throw new Error(`${pet}'s ${move} never ended`);
}

const PETS = Object.keys(CLIP_COMPANIONS) as ClipPet[];

// A row of her actions table played on her picture.
describe("an action shown alone on the settings page", () => {
  it("plays a state's loop from its entry, one round, and its way out", () => {
    for (const pet of PETS) {
      for (const move of ["thinking", "working", "approval"] as const) {
        expect(shown(pet, move), `${pet} ${move}`).toEqual([`${move} enter`, `${move} hold`, `${move} exit`]);
      }
    }
  });

  it("plays her idle loop from its entry for one round: nothing else draws her out of it", () => {
    for (const pet of PETS) expect(shown(pet, "idle"), pet).toEqual(["idle enter", "idle hold"]);
  });

  it("plays a reaction whole, with no round of her idle loop before it", () => {
    for (const pet of PETS) {
      expect(shown(pet, "completed"), pet).toEqual(["completed once"]);
      expect(shown(pet, "error"), pet).toEqual(["error once"]);
    }
  });

  it("plays the long task from her change into her focused form to her change back", () => {
    // Synchord's too, since her focus form came in.
    for (const pet of PETS) expect(shown(pet, "agent"), pet).toEqual(["agent before", "agent enter", "agent hold", "agent exit", "agent after"]);
  });

  it("plays her doze into it, a round, and out", () => {
    for (const pet of PETS) expect(shown(pet, "doze"), pet).toEqual(["doze enter", "doze hold", "doze exit"]);
  });

  it("has a plan for every row of every companion's table", () => {
    for (const pet of PETS) for (const move of COMPANION_MOVES) expect(movePlan(CLIP_COMPANIONS[pet], move), `${pet} ${move}`).toBeDefined();
  });
});
