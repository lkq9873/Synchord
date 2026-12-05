import { describe, expect, it } from "vitest";
import { DEFAULT_SHORTCUTS, commandForKeyboardEvent, shortcutChordFromEvent, normalizeShortcutChord, shortcutConflict, validShortcutBindings } from "./shortcuts";

describe("shortcut registry", () => {
  it("normalizes chords and retains a unique complete default map", () => {
    expect(normalizeShortcutChord("shift+mod+p")).toBe("Mod+Shift+P");
    expect(validShortcutBindings(DEFAULT_SHORTCUTS)).toBe(true);
    expect(shortcutConflict(DEFAULT_SHORTCUTS, "new_session", "Mod+Comma")).toBe("settings");
  });
  it("honors input and composer scopes", () => {
    const input = { closest: () => ({}) };
    // Enter sends and Mod+Enter breaks the line. Both are composer-scoped, so
    // both are asserted here: a pairing where one half silently does nothing is
    // worse than the old one, and Mod+Enter has no native textarea behaviour to
    // fall back on.
    const send = { key: "Enter", ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, target: input } as unknown as KeyboardEvent;
    expect(commandForKeyboardEvent(send, DEFAULT_SHORTCUTS, true)).toBe("send_or_steer");
    expect(commandForKeyboardEvent(send, DEFAULT_SHORTCUTS, false)).toBeUndefined();
    const newline = { key: "Enter", ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, target: input } as unknown as KeyboardEvent;
    expect(commandForKeyboardEvent(newline, DEFAULT_SHORTCUTS, true)).toBe("insert_newline");
    // Shift+Enter is nobody's binding, so it falls through to the textarea's
    // own line break rather than sending a half-written message.
    const shifted = { key: "Enter", ctrlKey: false, metaKey: false, altKey: false, shiftKey: true, target: input } as unknown as KeyboardEvent;
    expect(commandForKeyboardEvent(shifted, DEFAULT_SHORTCUTS, true)).toBeUndefined();
    const panel = { key: "l", ctrlKey: true, metaKey: false, altKey: false, shiftKey: true, target: input } as unknown as KeyboardEvent;
    expect(commandForKeyboardEvent(panel, DEFAULT_SHORTCUTS, false)).toBeUndefined();
  });
});

describe("an input method is not a shortcut", () => {
  /**
   * Reported from use: one Chinese message arrived as two. An earlier decision made Enter the
   * send key, and the Enter that accepts an IME candidate is a `keydown` whose
   * `key` is "Enter" -- so the first Enter shipped whatever was already
   * committed and the second shipped the rest. Mod+Enter never had this
   * problem because no input method claims a modified Enter.
   *
   * This is not decoration on the send path: the same keystroke would fire
   * *every* composer-scoped binding mid-composition.
   */
  const key = (over: Record<string, unknown>) =>
    ({ key: "Enter", ctrlKey: false, metaKey: false, altKey: false, shiftKey: false,
       target: { closest: () => ({}) }, ...over }) as unknown as KeyboardEvent;

  it("ignores Enter while the composition is still open", () => {
    expect(commandForKeyboardEvent(key({ isComposing: true }), DEFAULT_SHORTCUTS, true)).toBeUndefined();
    // Browsers that report it through the legacy field instead.
    expect(commandForKeyboardEvent(key({ keyCode: 229 }), DEFAULT_SHORTCUTS, true)).toBeUndefined();
  });

  it("sends on the Enter that follows, once the composition has closed", () => {
    expect(commandForKeyboardEvent(key({ isComposing: false }), DEFAULT_SHORTCUTS, true)).toBe("send_or_steer");
    expect(commandForKeyboardEvent(key({}), DEFAULT_SHORTCUTS, true)).toBe("send_or_steer");
  });

  it("covers every binding, not only the send key", () => {
    // A composing keystroke must not reach any command: mid-composition an
    // IME can deliver the letters of the word being typed.
    const settings = key({ key: "," , ctrlKey: true, isComposing: true });
    expect(commandForKeyboardEvent(settings, DEFAULT_SHORTCUTS, false)).toBeUndefined();
    expect(shortcutChordFromEvent(key({ isComposing: true }))).toBeUndefined();
  });
});
