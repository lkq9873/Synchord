import { describe, expect, it } from "vitest";

import {
  BACKGROUND_VISIBILITY,
  applyLocalBackground,
  readBackgroundVisibility,
  readLocalBackground,
  validDocument,
  writeBackgroundVisibility,
  writeLocalBackground,
} from "./localBackground";
import type { LocalImage } from "./localMedia";

function storage(): Storage {
  const values = new Map<string, string>();
  return {
    get length() { return values.size; },
    clear: () => values.clear(),
    getItem: (key) => values.get(key) ?? null,
    key: (index) => [...values.keys()][index] ?? null,
    removeItem: (key) => void values.delete(key),
    setItem: (key, value) => void values.set(key, value),
  };
}

const IMAGE: LocalImage = { mimeType: "image/png", width: 4, height: 3, dataUrl: "data:image/png;base64,iVBORw0KGgo=" };

function root() {
  const set = new Map<string, string>();
  const element = { style: { setProperty: (name: string, value: string) => set.set(name, value), removeProperty: (name: string) => set.delete(name) } };
  return { element: element as unknown as HTMLElement, set };
}

/**
 * How much of a background picture shows is the user's (the
 * centre of the window had covered it). It is kept with the picture.
 */
describe("a background picture's visibility", () => {
  it("reads a picture saved before it existed, at the default", () => {
    const store = storage();
    store.setItem("synchord.desktop.background.v1", JSON.stringify({ schemaVersion: 1, ...IMAGE }));
    expect(readLocalBackground(store)).toEqual(IMAGE);
    expect(readBackgroundVisibility(store)).toBe(BACKGROUND_VISIBILITY.default);
  });

  it("keeps a new visibility with the picture, and keeps it when the picture changes", () => {
    const store = storage();
    expect(writeBackgroundVisibility(60, store)).toBe(false);
    expect(writeLocalBackground(IMAGE, store)).toBe(true);
    expect(writeBackgroundVisibility(60, store)).toBe(true);
    expect(readBackgroundVisibility(store)).toBe(60);
    expect(readLocalBackground(store)).toEqual(IMAGE);
    expect(writeLocalBackground({ ...IMAGE, width: 8 }, store, readBackgroundVisibility(store))).toBe(true);
    expect(readBackgroundVisibility(store)).toBe(60);
  });

  it("refuses a visibility outside its range or a stray key", () => {
    const store = storage();
    writeLocalBackground(IMAGE, store);
    expect(writeBackgroundVisibility(BACKGROUND_VISIBILITY.max + 5, store)).toBe(false);
    expect(writeBackgroundVisibility(12.5, store)).toBe(false);
    expect(validDocument({ schemaVersion: 1, ...IMAGE, visibility: 5 })).toBe(false);
    expect(validDocument({ schemaVersion: 1, ...IMAGE, opacity: 50 })).toBe(false);
    expect(validDocument({ schemaVersion: 1, ...IMAGE, visibility: 50 })).toBe(true);
  });

  it("lays the theme's veil over the picture as thick as the picture is faint", () => {
    const { element, set } = root();
    applyLocalBackground(IMAGE, element, 40);
    expect(set.get("--background-veil")).toBe("60%");
    expect(set.get("--workbench-background-image")).toContain(IMAGE.dataUrl);
    applyLocalBackground(undefined, element, 40);
    expect(set.has("--background-veil")).toBe(false);
    expect(set.has("--workbench-background-image")).toBe(false);
  });
});
