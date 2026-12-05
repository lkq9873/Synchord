import { describe, expect, it } from "vitest";

import { uiTextFor } from "./i18n";
import { displayName, greeting, initials, periodOf, readUserProfile, validDocument, writeUserProfile } from "./userProfile";

function memory(): Storage {
  const values = new Map<string, string>();
  return {
    get length() { return values.size; },
    clear: () => values.clear(),
    getItem: (key) => values.get(key) ?? null,
    key: (index) => [...values.keys()][index] ?? null,
    removeItem: (key) => { values.delete(key); },
    setItem: (key, value) => { values.set(key, value); },
  };
}

const PICTURE = { mimeType: "image/png" as const, width: 128, height: 128, dataUrl: "data:image/png;base64,AA==" };

describe("the user's profile", () => {
  it("keeps a trimmed name and a picture, and reads nothing it would refuse", () => {
    const storage = memory();
    expect(readUserProfile(storage)).toEqual({ name: "" });
    expect(writeUserProfile({ name: "  Ada Lovelace ", avatar: PICTURE }, storage)).toBe(true);
    expect(readUserProfile(storage)).toEqual({ name: "Ada Lovelace", avatar: PICTURE });
    expect(writeUserProfile({ name: "Kai", avatar: { ...PICTURE, width: 4096 } }, storage)).toBe(false);
    storage.setItem("synchord.desktop.profile.v1", JSON.stringify({ schemaVersion: 1, name: "Kai\u0007" }));
    expect(readUserProfile(storage)).toEqual({ name: "" });
    expect(validDocument({ schemaVersion: 1, name: "Kai", extra: true })).toBe(false);
  });

  it("stands in the computer account's name for none of its own", () => {
    expect(displayName({ name: "" }, "Ada Lovelace")).toBe("Ada Lovelace");
    expect(displayName({ name: " Ada " }, "Ada Lovelace")).toBe("Ada");
    expect(displayName({ name: "" }, null)).toBe("");
  });

  it("takes initials from the first two words, or a single script's first character", () => {
    expect(initials("Ada Lovelace")).toBe("AL");
    expect(initials("ada")).toBe("A");
    expect(initials("王小明")).toBe("王");
    expect(initials("  ")).toBe("");
  });
});

describe("the start page's greeting", () => {
  it("names each part of the day by the hour", () => {
    expect([5, 10, 11, 12, 13, 17, 18, 22, 23, 0, 4].map(periodOf)).toEqual([
      "morning", "morning", "noon", "noon", "afternoon", "afternoon", "evening", "evening", "night", "night", "night",
    ]);
  });

  it("greets by name in the reader's language, the same all day and another way the next", () => {
    const zh = uiTextFor("zh-Hans").profile.greetings;
    const morning = new Date(2026, 8, 29, 8, 0);
    const later = new Date(2026, 8, 29, 9, 30);
    const next = new Date(2026, 8, 30, 8, 0);
    expect(greeting(morning, "Kai", zh)).toBe(greeting(later, "Kai", zh));
    expect(greeting(morning, "Kai", zh)).not.toBe(greeting(next, "Kai", zh));
    expect([greeting(morning, "Kai", zh), greeting(next, "Kai", zh)].sort()).toEqual(["Kai，新的一天从哪儿开始？", "早上好，Kai"].sort());
    expect(greeting(new Date(2026, 8, 29, 23, 30), "", zh)).toMatch(/^(夜深了|还在忙吗？)$/);
    expect(greeting(new Date(2026, 8, 29, 19, 0), "Kai", uiTextFor("en").profile.greetings)).toMatch(/Kai/);
  });
});
