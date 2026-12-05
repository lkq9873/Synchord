// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";

import { SLOT_COUNT, SLOT_TEXT_MAX, emptySlots, readPromptSlots, slotKey, slotOfKey, slotTitle, writePromptSlots } from "./promptSlots";

beforeEach(() => localStorage.clear());

describe("the ten kept prompts", () => {
  it("are kept on this computer and read back, numbered 1 to 9 then 0", () => {
    expect(readPromptSlots()).toEqual(emptySlots());
    const slots = emptySlots();
    slots[0] = { name: "Review", text: "Review this change against AGENTS.md" };
    slots[9] = { name: "", text: "Write the handoff\nwith the checks" };
    expect(writePromptSlots(slots)).toBe(true);
    expect(readPromptSlots()).toEqual(slots);
    expect([slotKey(0), slotKey(8), slotKey(9)]).toEqual(["1", "9", "0"]);
    expect([slotOfKey("1"), slotOfKey("9"), slotOfKey("0"), slotOfKey("a")]).toEqual([0, 8, 9, undefined]);
    // Without a name, its first line.
    expect(slotTitle(slots[9]!)).toBe("Write the handoff");
  });

  it("refuses what would not read back, and leaves a slot that does not read empty", () => {
    const slots = emptySlots();
    expect(writePromptSlots([...slots, null])).toBe(false);
    slots[1] = { name: "x", text: "   " };
    expect(writePromptSlots(slots)).toBe(false);
    slots[1] = { name: "x", text: "y".repeat(SLOT_TEXT_MAX + 1) };
    expect(writePromptSlots(slots)).toBe(false);
    localStorage.setItem("synchord.desktop.promptSlots.v1", JSON.stringify({ schemaVersion: 1, slots: [{ name: "ok", text: "fine" }, { name: 3, text: "bad" }] }));
    const read = readPromptSlots();
    expect(read).toHaveLength(SLOT_COUNT);
    expect(read[0]).toEqual({ name: "ok", text: "fine" });
    expect(read[1]).toBeNull();
    localStorage.setItem("synchord.desktop.promptSlots.v1", "{not json");
    expect(readPromptSlots()).toEqual(emptySlots());
  });
});
