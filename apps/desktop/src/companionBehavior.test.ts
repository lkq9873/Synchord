import { describe, expect, it } from "vitest";

import { DEFAULT_COMPANION_BEHAVIOR, isQuietHour, readCompanionBehavior, writeCompanionBehavior } from "./companionBehavior";

function memory(): Pick<Storage, "getItem" | "setItem"> & { saved: Map<string, string> } {
  const saved = new Map<string, string>();
  return { saved, getItem: (key) => saved.get(key) ?? null, setItem: (key, value) => { saved.set(key, value); } };
}

describe("the companion's switches", () => {
  it("starts with everything on but the quiet night, and keeps what was switched", () => {
    const storage = memory();
    expect(readCompanionBehavior(storage)).toEqual({ actions: true, wander: true, bubbles: true, quietNight: false });
    writeCompanionBehavior({ ...DEFAULT_COMPANION_BEHAVIOR, actions: false, quietNight: true }, storage);
    expect(readCompanionBehavior(storage)).toEqual({ actions: false, wander: true, bubbles: true, quietNight: true });
  });

  it("takes each switch it can read and the default for the rest", () => {
    const storage = memory();
    storage.setItem("synchord.companion.behavior.v1", JSON.stringify({ wander: false, bubbles: "no" }));
    expect(readCompanionBehavior(storage)).toEqual({ ...DEFAULT_COMPANION_BEHAVIOR, wander: false });
    storage.setItem("synchord.companion.behavior.v1", "{not json");
    expect(readCompanionBehavior(storage)).toEqual(DEFAULT_COMPANION_BEHAVIOR);
    expect(readCompanionBehavior(undefined)).toEqual(DEFAULT_COMPANION_BEHAVIOR);
  });

  it("keeps quiet from eleven at night to seven in the morning", () => {
    const at = (hour: number) => new Date(2026, 9, 26, hour, 30).getTime();
    expect([22, 23, 2, 6, 7].map((hour) => isQuietHour(at(hour)))).toEqual([false, true, true, true, false]);
  });
});
