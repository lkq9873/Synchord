import { describe, expect, it } from "vitest";
import { CLIP_COMPANIONS, isClipPet, strideDistance, strideSteps, type Stride } from "./companionClips";
import { COMPANION_PACKS, packFile, type PackPet } from "./companionPacks";
import { profileOfPet } from "./companionProfiles";
import { COMPANION_PETS } from "./desktopSettings";

// A walk's frames carry the window (CompanionVideo.tsx): each frame she steps
// into is one stride's length, and the turns carry nothing.
const STRIDE: Stride = { perFrame: 30, fps: 24, enterFrom: 24, enterFrames: 40, holdFrames: 22, exitSteps: 23 };

describe("a walk's stride", () => {
  it("counts the frames she steps into, part by part, however the frames arrive", () => {
    // Turning: nothing until her first planted step, then each frame after it.
    expect(strideSteps(STRIDE, "enter", -1, 24)).toBe(0);
    expect(strideSteps(STRIDE, "enter", 24, 25)).toBe(1);
    expect(strideSteps(STRIDE, "enter", -1, 39)).toBe(15);
    // A frame dropped is still a step taken; one drawn twice is not two.
    expect(strideSteps(STRIDE, "enter", 26, 29)).toBe(3);
    expect(strideSteps(STRIDE, "enter", 29, 29)).toBe(0);
    // Every frame of a hold, its first too: the step into it from the part before.
    expect(strideSteps(STRIDE, "hold", -1, 0)).toBe(1);
    expect(strideSteps(STRIDE, "hold", -1, 21)).toBe(22);
    // Her last steps as she slows, then the turn back carries nothing.
    expect(strideSteps(STRIDE, "exit", -1, 22)).toBe(23);
    expect(strideSteps(STRIDE, "exit", 22, 58)).toBe(0);
  });

  it("says how far a walk of so many strides goes", () => {
    expect(strideDistance(STRIDE, 0)).toBe(30 * (15 + 23));
    expect(strideDistance(STRIDE, 2)).toBe(30 * (15 + 44 + 23));
  });

  it("is registered for both of Synchord's walks, within their parts", () => {
    for (const scene of ["walk-left", "walk-right"] as const) {
      const stride = CLIP_COMPANIONS.synchord.held?.[scene]?.stride;
      expect(stride).toBeDefined();
      expect(stride!.perFrame).toBeGreaterThan(0);
      expect(stride!.enterFrom).toBeLessThan(stride!.enterFrames);
      expect(stride!.holdFrames).toBeGreaterThan(stride!.fps / 2);
    }
  });
});

/**
 * A character's clips are downloaded when she is chosen (GPT, then Gemini on 2026-11-08, Muse and Grok on 2026-11-09, Claude on 2026-11-10): every clip of hers is a file of
 * her published set, served once the host has it whole, and every file of the
 * set is one of her clips; her still is in the installer.
 */
describe("a companion downloaded when chosen", () => {
  it.each(Object.keys(COMPANION_PACKS) as PackPet[])("names each clip of %s by her set's catalogue, and every file of it", (pet) => {
    expect(isClipPet(pet)).toBe(true);
    const sources: string[] = [];
    const walk = (value: unknown) => {
      if (!value || typeof value !== "object") return;
      for (const [key, inner] of Object.entries(value)) {
        if (key === "src" && typeof inner === "string") sources.push(inner);
        else walk(inner);
      }
    };
    const { still, ...clips } = CLIP_COMPANIONS[pet];
    walk(clips);
    const names = COMPANION_PACKS[pet].files.map((file) => file.name);
    expect(sources.sort()).toEqual(names.map((name) => packFile(pet, name)).sort());
    expect(sources[0]).toMatch(new RegExp(`^companion-packs/${pet}/${COMPANION_PACKS[pet].revision}/${pet}-[a-z-]+\\.webm$`));
    expect(still).not.toMatch(/^companion-packs\//);
    expect(COMPANION_PACKS[pet].base).toMatch(new RegExp(`^https://[^/]+/.*${COMPANION_PACKS[pet].revision}/$`));
    for (const file of COMPANION_PACKS[pet].files) expect(file.sha256).toMatch(/^[0-9a-f]{64}$/);
  });

  it("lets each be chosen, with her profile", () => {
    for (const pet of Object.keys(COMPANION_PACKS)) {
      expect(COMPANION_PETS).toContain(pet);
      expect(profileOfPet(pet)?.id).toBe(pet);
    }
  });
});
