import { describe, expect, it } from "vitest";
import { COMPANION_PETS, COMPANION_PICKER_IDS, DEFAULT_DESKTOP_SETTINGS, effectiveTheme, nameForAgent, readDesktopSettings, writeDesktopSettings, type AgentPresentationPreference, type DesktopSettings } from "./desktopSettings";
import { DEFAULT_SHORTCUTS } from "./shortcuts";
import { DEFAULT_WORKBENCH_LAYOUT, cloneWorkbenchLayout, legacyWorkbenchLayoutView, updateWorkbenchPanel } from "./workbenchLayout";

class MemoryStorage {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}
function configured(): DesktopSettings {
  const layout = updateWorkbenchPanel(updateWorkbenchPanel(cloneWorkbenchLayout(), "navigation", { size: 312 }), "inspector", { size: 720 });
  layout.preset = "file_focus";
  return {
    ...DEFAULT_DESKTOP_SETTINGS, theme: "light", distro: "Ubuntu-24.04", agentdPath: "/home/user/agentd",
    layout,
    appearance: { ...DEFAULT_DESKTOP_SETTINGS.appearance, uiFontFamily: "serif", uiFontSize: 15, diffStyle: "both" },
    shortcuts: { ...DEFAULT_SHORTCUTS, settings: "Mod+Shift+Comma" },
    agentPresentation: [{ agent: "codex", alias: "Work Codex", accent: "violet", avatarStyle: "initials" }],
  };
}
describe("versioned Desktop settings", () => {
  it("round-trips strict schema-v10 preferences", () => {
    const storage = new MemoryStorage(); const settings = configured();
    writeDesktopSettings(settings, storage);
    expect(readDesktopSettings(storage)).toEqual(settings);
  });
  it("round-trips every companion there is", () => {
    for (const companionPet of COMPANION_PETS) {
      const storage = new MemoryStorage();
      writeDesktopSettings({ ...configured(), companionPet }, storage);
      expect(readDesktopSettings(storage).companionPet).toBe(companionPet);
    }
  });

  /**
   * The custom companion, an imported atlas, was removed on 2026-11-24.
   * Settings that still name her wear Synchord's, whichever version saved
   * them, and keep everything else: refused, the stored companion would have
   * failed the whole document. Her place in the picker's order drops out,
   * and what is written back names her nowhere.
   */
  it("reads a stored custom companion as Synchord's, keeping everything else", () => {
    const current = new MemoryStorage();
    current.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), companionPet: "custom", companionOrder: ["custom", "muse", "synchord", "grok", "gpt", "gemini", "claude"] }));
    const read = readDesktopSettings(current);
    expect(read).toEqual({ ...configured(), companionPet: "synchord", companionOrder: ["muse", "synchord", "grok", "gpt", "gemini", "claude"] });
    writeDesktopSettings(read, current);
    const written = JSON.parse(current.getItem("synchord.desktop.settings.v11")!) as DesktopSettings;
    expect(written.companionPet).toBe("synchord");
    expect(written.companionOrder).toEqual(["muse", "synchord", "grok", "gpt", "gemini", "claude"]);

    const { companionOrder: _order, ...rest } = configured();
    const v10 = new MemoryStorage();
    v10.setItem("synchord.desktop.settings.v10", JSON.stringify({ ...rest, schemaVersion: 10, companionPet: "custom" }));
    expect(readDesktopSettings(v10)).toEqual({ ...configured(), companionPet: "synchord" });
    const v9 = new MemoryStorage();
    v9.setItem("synchord.desktop.settings.v9", JSON.stringify({ ...rest, schemaVersion: 9, companionPet: "custom" }));
    expect(readDesktopSettings(v9)).toMatchObject({ companionPet: "synchord", theme: "light", distro: "Ubuntu-24.04", companionOrder: [...COMPANION_PICKER_IDS] });
  });

  /**
   * The Neo mage set retired on 2026-10-27. Anyone wearing one wears
   * Synchord's, and the rest of the document is kept: refused, the stored
   * companion would have failed the whole file, and the default one (Neo
   * Battle Mage, which most wore) with it.
   */
  it("wears a retired companion as Synchord's, keeping everything else", () => {
    for (const retired of ["battle-mage", "enchantress", "summoner", "elemental-master", "witch"]) {
      const storage = new MemoryStorage();
      storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), companionPet: retired }));
      expect(readDesktopSettings(storage)).toEqual({ ...configured(), companionPet: "synchord" });
    }
  });
  /**
   * Claude's first video companion retired on 2026-10-27 (worn as Synchord's
   * since); her new set came on 2026-11-10 under the same id, so one still
   * stored wears her again, the rest of the document kept.
   */
  it("wears Claude again where her first companion is still stored", () => {
    const storage = new MemoryStorage();
    storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), companionPet: "claude" }));
    expect(readDesktopSettings(storage)).toEqual({ ...configured(), companionPet: "claude" });
  });
  it("migrates schema-v8 onto the companion defaults that exist now", () => {
    const storage = new MemoryStorage();
    const current = configured();
    const { companionPet: _pet, companionOrder: _order, companionSize: _size, ...v8 } = current;
    storage.setItem("synchord.desktop.settings.v8", JSON.stringify({ ...v8, schemaVersion: 8 }));
    expect(readDesktopSettings(storage)).toEqual({ ...current, companionPet: "synchord", companionOrder: [...COMPANION_PICKER_IDS], companionSize: 120 });
  });

  /**
   * An earlier change removed Delphine, Orbit and Sprout. Anyone wearing one has to land on
   * a companion that still renders: leaving the stored id alone would point the
   * companion window at nothing, and it would show an empty frame forever.
   */
  it("moves a removed companion onto one that still exists", () => {
    for (const gone of ["maid", "orbit", "sprout"]) {
      const storage = new MemoryStorage();
      const { companionOrder: _order, ...rest } = configured();
      storage.setItem("synchord.desktop.settings.v10", JSON.stringify({ ...rest, schemaVersion: 10, companionPet: gone }));
      const migrated = readDesktopSettings(storage);
      expect(migrated.companionPet).toBe("synchord");
      expect(migrated.companionOrder).toEqual([...COMPANION_PICKER_IDS]);
      // And the rest of the document survives. Without the fallback the
      // candidate fails validation and the whole file is replaced by defaults,
      // which lands on the same companion by coincidence while quietly
      // discarding the theme, distro and shortcuts the user had chosen.
      expect(migrated.theme).toBe(rest.theme);
      expect(migrated.distro).toBe(rest.distro);
      expect(migrated.shortcuts).toEqual(rest.shortcuts);
      expect(migrated.activeSkinId).toBe(rest.activeSkinId);
    }
  });

  /**
   * The stored order is repaired, never refused: refusing it failed the whole
   * document, so the first companion added after someone had dragged one
   * would have reset their theme, layout and shortcuts with it. Every
   * companion is listed exactly once -- none hidden, none drawn twice, no row
   * for one that was removed -- and what the user arranged keeps its order.
   */
  it("repairs a stored picker order into every companion once, keeping the user's arrangement", () => {
    const cases: [unknown, string[]][] = [
      [["muse", "custom", "synchord"], ["claude", "gpt", "gemini", "grok", "muse", "synchord"]],
      [[...COMPANION_PICKER_IDS, "custom"], [...COMPANION_PICKER_IDS]],
      [["muse", "muse", "battle-mage", "synchord", "grok", "gpt", "claude", "gemini"], ["muse", "synchord", "grok", "gpt", "claude", "gemini"]],
      [["maid", "witch", "custom", "claude"], ["synchord", "gpt", "gemini", "grok", "muse", "claude"]],
      ["not-an-array", [...COMPANION_PICKER_IDS]],
    ];
    for (const [order, repaired] of cases) {
      const storage = new MemoryStorage();
      storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), companionOrder: order }));
      expect(readDesktopSettings(storage)).toEqual({ ...configured(), companionOrder: repaired });
    }
    // A whole one is kept exactly as stored.
    const good = new MemoryStorage();
    const reordered = ["muse", "synchord", "grok", "gpt", "gemini", "claude"];
    good.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), companionOrder: reordered }));
    expect(readDesktopSettings(good).companionOrder).toEqual(reordered);
  });

  /**
   * Synchord's characters came after people had arranged the drawn ones:
   * they go first, in their declared order, and the drawn ones and the custom
   * companion, all removed since, drop out.
   */
  it("puts characters added since the order was stored first", () => {
    const storage = new MemoryStorage();
    const before = ["witch", "custom", "battle-mage", "enchantress", "summoner", "elemental-master"];
    storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), companionOrder: before }));
    expect(readDesktopSettings(storage)).toEqual({ ...configured(), companionOrder: [...COMPANION_PICKER_IDS] });
  });

  /** A companion that survived is left where the user put it. */
  it("keeps a companion that still exists", () => {
    const storage = new MemoryStorage();
    const { companionOrder: _order, ...rest } = configured();
    storage.setItem("synchord.desktop.settings.v10", JSON.stringify({ ...rest, schemaVersion: 10, companionPet: "gpt" }));
    expect(readDesktopSettings(storage).companionPet).toBe("gpt");
  });
  it("migrates strict schema-v7, v6, and schema-v5 geometry", () => {
    const storage = new MemoryStorage();
    const previous = configured();
    storage.setItem("synchord.desktop.settings.v7", JSON.stringify({
      schemaVersion: 7, theme: previous.theme, distro: previous.distro, agentdPath: previous.agentdPath,
      layout: previous.layout, appearance: previous.appearance, shortcuts: previous.shortcuts, agentPresentation: previous.agentPresentation,
    }));
    expect(readDesktopSettings(storage)).toEqual(previous);
    const v6 = new MemoryStorage();
    v6.setItem("synchord.desktop.settings.v6", JSON.stringify({
      schemaVersion: 6, theme: previous.theme, distro: previous.distro, agentdPath: previous.agentdPath,
      layout: legacyWorkbenchLayoutView(previous.layout), appearance: previous.appearance, shortcuts: previous.shortcuts, agentPresentation: previous.agentPresentation,
    }));
    expect(readDesktopSettings(v6)).toEqual(previous);

    const older = new MemoryStorage();
    older.setItem("synchord.desktop.settings.v5", JSON.stringify({ schemaVersion: 5, theme: "dark", distro: "Ubuntu", agentdPath: "agentd", layout: { ...legacyWorkbenchLayoutView(DEFAULT_WORKBENCH_LAYOUT), rightWidth: 500 } }));
    const migratedOlder = readDesktopSettings(older);
    expect(migratedOlder.schemaVersion).toBe(11);
    expect(migratedOlder.locale).toBe("en");
    expect(migratedOlder.companionVisible).toBe(false);
    expect(legacyWorkbenchLayoutView(migratedOlder.layout).rightWidth).toBe(500);
    expect(migratedOlder.shortcuts).toEqual(DEFAULT_SHORTCUTS);
  });
  it("migrates strict schema-v4 through v1 and the legacy theme key", () => {
    const cases = [
      [4, { leftWidth: 312, rightWidth: 500, fileTreeWidth: 300, terminalHeight: 320, leftCollapsed: true, rightCollapsed: false, fileTreeCollapsed: true, recentFilesCollapsed: true, terminalCollapsed: false }],
      [3, { leftWidth: 312, rightWidth: 500, fileTreeWidth: 300, leftCollapsed: true, rightCollapsed: false, fileTreeCollapsed: true, recentFilesCollapsed: true }],
      [2, { leftWidth: 312, rightWidth: 360, leftCollapsed: true, rightCollapsed: false }],
    ] as const;
    for (const [version, layout] of cases) {
      const storage = new MemoryStorage();
      storage.setItem(`synchord.desktop.settings.v${version}`, JSON.stringify({ schemaVersion: version, theme: "light", distro: "Ubuntu", agentdPath: "agentd", layout }));
      const migrated = readDesktopSettings(storage);
      expect(migrated.schemaVersion).toBe(11);
      expect(legacyWorkbenchLayoutView(migrated.layout).leftWidth).toBe(312);
      expect(migrated.layout.preset).toBe("default");
    }
    const bootstrap = new MemoryStorage();
    bootstrap.setItem("synchord.desktop.settings.v1", JSON.stringify({ schemaVersion: 1, theme: "light", distro: "Ubuntu", agentdPath: "agentd" }));
    expect(readDesktopSettings(bootstrap).theme).toBe("light");
    const legacy = new MemoryStorage(); legacy.setItem("synchord.theme", "light");
    expect(readDesktopSettings(legacy).theme).toBe("light");
  });
  it("rejects unknown fields, invalid ranges, duplicates, and shortcut conflicts", () => {
    const storage = new MemoryStorage();
    storage.setItem("synchord.desktop.settings.v9", JSON.stringify({ ...configured(), secret: "must not persist" }));
    expect(readDesktopSettings(storage)).toEqual(DEFAULT_DESKTOP_SETTINGS);
    expect(() => writeDesktopSettings({ ...configured(), appearance: { ...configured().appearance, uiFontSize: 99 } }, storage)).toThrow(/strict/);
    expect(() => writeDesktopSettings({ ...configured(), agentPresentation: [configured().agentPresentation[0], configured().agentPresentation[0]] }, storage)).toThrow(/strict/);
    expect(() => writeDesktopSettings({ ...configured(), shortcuts: { ...configured().shortcuts, new_session: configured().shortcuts.settings } }, storage)).toThrow(/strict/);
    const duplicatePanels = configured();
    duplicatePanels.layout.panels[1] = { ...duplicatePanels.layout.panels[0] };
    expect(() => writeDesktopSettings(duplicatePanels, storage)).toThrow(/strict/);
  });
  it("drops a removed Agent's presentation instead of resetting the profile", () => {
    // Copilot was removed on 2026-09-23; a profile saved before then can still name it.
    const storage = new MemoryStorage();
    const saved = { ...configured(), agentPresentation: [...configured().agentPresentation, { agent: "copilot", alias: "", accent: "blue", avatarStyle: "glyph" }] };
    storage.setItem("synchord.desktop.settings.v11", JSON.stringify(saved));
    expect(readDesktopSettings(storage)).toEqual(configured());
  });
  /**
   * "Translucent navigation" was removed on 2026-10-14 (it changed nothing
   * without a background picture, and hid more of one). Every profile saved
   * before then names it, on or off, and the appearance's keys are checked
   * exactly: without this the whole record would fail and take the theme,
   * the layout and the shortcuts with it.
   */
  it("drops the retired translucent navigation instead of resetting the profile", () => {
    for (const chosen of [true, false]) {
      const storage = new MemoryStorage();
      const saved = { ...configured(), appearance: { ...configured().appearance, translucentSidebar: chosen } };
      storage.setItem("synchord.desktop.settings.v11", JSON.stringify(saved));
      expect(readDesktopSettings(storage)).toEqual(configured());
      expect(readDesktopSettings(storage).appearance).not.toHaveProperty("translucentSidebar");
      // The next save writes the record without it, even handed the old shape.
      writeDesktopSettings(saved as unknown as DesktopSettings, storage);
      expect(storage.getItem("synchord.desktop.settings.v11")).not.toContain("translucentSidebar");
      expect(readDesktopSettings(storage)).toEqual(configured());
    }
    // An older record carries it through its migration.
    const older = new MemoryStorage();
    const { companionOrder: _order, ...rest } = configured();
    older.setItem("synchord.desktop.settings.v10", JSON.stringify({ ...rest, schemaVersion: 10, appearance: { ...rest.appearance, translucentSidebar: true } }));
    expect(readDesktopSettings(older)).toEqual(configured());
    // A key that never was one is still refused, with the record it is in.
    const unknown = new MemoryStorage();
    unknown.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), appearance: { ...configured().appearance, glow: true } }));
    expect(readDesktopSettings(unknown)).toEqual(DEFAULT_DESKTOP_SETTINGS);
  });
  /**
   * The interface fonts grew on 2026-10-14: a font's own name joined the
   * record and "Humanist" left the list. Every profile saved before then
   * lacks the first, and some name the second.
   */
  it("reads a profile saved before the fonts grew, and keeps Humanist as the font it was", () => {
    const { uiFontCustom: _custom, ...before } = configured().appearance;
    const storage = new MemoryStorage();
    storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), appearance: before }));
    expect(readDesktopSettings(storage)).toEqual(configured());
    const humanist = new MemoryStorage();
    humanist.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), appearance: { ...before, uiFontFamily: "humanist" } }));
    expect(readDesktopSettings(humanist)).toEqual({ ...configured(), appearance: { ...configured().appearance, uiFontFamily: "custom", uiFontCustom: "Segoe UI" } });
    // An older record takes the same way through its migration.
    const older = new MemoryStorage();
    const { companionOrder: _order, ...rest } = configured();
    older.setItem("synchord.desktop.settings.v10", JSON.stringify({ ...rest, schemaVersion: 10, appearance: { ...before, uiFontFamily: "humanist" } }));
    expect(readDesktopSettings(older).appearance).toMatchObject({ uiFontFamily: "custom", uiFontCustom: "Segoe UI", uiFontSize: 15 });
    // A font of the person's own is written and read back by its name.
    const named: DesktopSettings = { ...configured(), appearance: { ...configured().appearance, uiFontFamily: "custom", uiFontCustom: "LXGW WenKai" } };
    const kept = new MemoryStorage();
    writeDesktopSettings(named, kept);
    expect(readDesktopSettings(kept)).toEqual(named);
    // A name that could not stand between quotes is refused like any bad value.
    for (const uiFontCustom of ['A", serif; --x: "', "tab\there", " padded ", "x".repeat(81)]) {
      const bad = new MemoryStorage();
      bad.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), appearance: { ...configured().appearance, uiFontFamily: "custom", uiFontCustom } }));
      expect(readDesktopSettings(bad)).toEqual(DEFAULT_DESKTOP_SETTINGS);
    }
    // A family that never was one, too.
    const unknown = new MemoryStorage();
    unknown.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), appearance: { ...configured().appearance, uiFontFamily: "comic" } }));
    expect(readDesktopSettings(unknown)).toEqual(DEFAULT_DESKTOP_SETTINGS);
  });
  /**
   * The transcript view joined the appearance on 2026-11-18: every profile
   * saved before then lacks it and opens in the default, Thinking.
   */
  it("reads a profile saved before the transcript view as the default view, and keeps one chosen", () => {
    const { transcriptView: _view, ...before } = configured().appearance;
    const storage = new MemoryStorage();
    storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), appearance: before }));
    expect(readDesktopSettings(storage).appearance.transcriptView).toBe("thinking");
    expect(readDesktopSettings(storage)).toEqual(configured());
    const chosen: DesktopSettings = { ...configured(), appearance: { ...configured().appearance, transcriptView: "verbose" } };
    const kept = new MemoryStorage();
    writeDesktopSettings(chosen, kept);
    expect(readDesktopSettings(kept)).toEqual(chosen);
    const unknown = new MemoryStorage();
    unknown.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), appearance: { ...configured().appearance, transcriptView: "summary" } }));
    expect(readDesktopSettings(unknown)).toEqual(DEFAULT_DESKTOP_SETTINGS);
  });
  it("resolves system theme", () => {
    expect(effectiveTheme("system", true)).toBe("dark");
    expect(effectiveTheme("system", false)).toBe("light");
    expect(effectiveTheme("dark", false)).toBe("dark");
  });
  it("enforces serialized and field capacity", () => {
    const storage = new MemoryStorage();
    expect(() => writeDesktopSettings({ ...configured(), distro: "x".repeat(129) }, storage)).toThrow(/strict/);
    storage.setItem("synchord.desktop.settings.v9", "x".repeat(32 * 1024 + 1));
    expect(readDesktopSettings(storage)).toEqual(DEFAULT_DESKTOP_SETTINGS);
  });
});

describe("Enter sends, and the settings that already exist say so", () => {
  /**
   * Changing DEFAULT_SHORTCUTS alone does nothing for anyone who has used the
   * app: their stored bindings are complete and valid, so the new default is
   * never consulted and the change looks like it did not happen. `insert_newline`
   * is a new command too, and `validShortcutBindings` demands the exact command
   * set -- so without the migration a v9 document is rejected outright and
   * takes the theme, layout and palette down with it.
   */
  function storedV9(shortcuts: Record<string, string>) {
    const storage = new MemoryStorage();
    const base = { ...DEFAULT_DESKTOP_SETTINGS, theme: "light" as const, distro: "Ubuntu", activeSkinId: "paper" };
    // A real v9 document predates `companionOrder`, which an earlier change added: building
    // the fixture from today's defaults would smuggle a key back into a
    // version that never had one, and the migration would rightly refuse it.
    const { schemaVersion: _drop, shortcuts: _also, companionOrder: _new, ...rest } = base;
    storage.setItem("synchord.desktop.settings.v9", JSON.stringify({ schemaVersion: 9, ...rest, shortcuts }));
    return storage;
  }

  const v9Defaults = { ...DEFAULT_SHORTCUTS, send_or_steer: "Mod+Enter" } as Record<string, string>;
  delete v9Defaults.insert_newline;

  it("moves an untouched binding to Enter and keeps the rest of the document", () => {
    // `new_session` is customised on purpose. Without it this test cannot tell
    // a correct migration from a wholesale reset to the defaults: the defaults
    // also say Enter and Mod+Enter, so every other assertion here passes either
    // way. It is the one binding whose survival proves the table was migrated
    // rather than thrown away.
    const migrated = readDesktopSettings(storedV9({ ...v9Defaults, new_session: "Mod+Shift+N" }));
    expect(migrated.schemaVersion).toBe(11);
    expect(migrated.shortcuts.send_or_steer).toBe("Enter");
    expect(migrated.shortcuts.insert_newline).toBe("Mod+Enter");
    expect(migrated.shortcuts.new_session).toBe("Mod+Shift+N");
    // The rest of the settings are the point of migrating rather than resetting.
    expect(migrated.theme).toBe("light");
    expect(migrated.activeSkinId).toBe("paper");
  });

  it("leaves a binding the user chose themselves alone", () => {
    const migrated = readDesktopSettings(storedV9({ ...v9Defaults, send_or_steer: "Mod+Shift+S", new_session: "Mod+Shift+N" }));
    expect(migrated.shortcuts.send_or_steer).toBe("Mod+Shift+S");
    expect(migrated.shortcuts.insert_newline).toBe("Mod+Enter");
    expect(migrated.shortcuts.new_session).toBe("Mod+Shift+N");
  });

  it("falls back to the default table only when the result would collide", () => {
    // Something else already bound by hand to Mod+Enter: the shortcut table is
    // reset, and nothing else in the document is.
    const migrated = readDesktopSettings(storedV9({ ...v9Defaults, send_or_steer: "Mod+Shift+S", stop_turn: "Mod+Enter" }));
    expect(migrated.shortcuts).toEqual(DEFAULT_SHORTCUTS);
    expect(migrated.activeSkinId).toBe("paper");
  });
});

describe("a shortcut added after the settings were saved", () => {
  // Every installed copy's stored table lacks a command when one joins; a
  // table must name the exact commands, so this would reset the whole document.
  function storedWithout(id: string, shortcuts: Record<string, string> = DEFAULT_SHORTCUTS) {
    const storage = new MemoryStorage();
    const { [id]: _new, ...before } = shortcuts;
    storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...DEFAULT_DESKTOP_SETTINGS, theme: "light", activeSkinId: "paper", shortcuts: before }));
    return storage;
  }

  it("takes its default and keeps everything the person had", () => {
    const read = readDesktopSettings(storedWithout("cycle_transcript_view", { ...DEFAULT_SHORTCUTS, new_session: "Mod+Shift+N" }));
    expect(read.shortcuts.cycle_transcript_view).toBe("Mod+O");
    expect(read.shortcuts.new_session).toBe("Mod+Shift+N");
    expect(read.theme).toBe("light");
    expect(read.activeSkinId).toBe("paper");
  });

  it("takes the next free chord where the person has its default bound to something else", () => {
    const read = readDesktopSettings(storedWithout("cycle_transcript_view", { ...DEFAULT_SHORTCUTS, quick_file: "Mod+O" }));
    expect(read.shortcuts.quick_file).toBe("Mod+O");
    expect(read.shortcuts.cycle_transcript_view).toBe("Mod+Shift+O");
    expect(read.theme).toBe("light");
  });

  it("is there too after a migration from a version before it", () => {
    const storage = new MemoryStorage();
    const { schemaVersion: _version, companionOrder: _order, shortcuts: _shortcuts, ...rest } = DEFAULT_DESKTOP_SETTINGS;
    const { cycle_transcript_view: _new, insert_newline: _line, ...v9 } = { ...DEFAULT_SHORTCUTS, send_or_steer: "Mod+Enter", new_session: "Mod+Shift+N" };
    storage.setItem("synchord.desktop.settings.v9", JSON.stringify({ schemaVersion: 9, ...rest, theme: "light", shortcuts: v9 }));
    const read = readDesktopSettings(storage);
    expect(read.shortcuts.cycle_transcript_view).toBe("Mod+O");
    expect(read.shortcuts.new_session).toBe("Mod+Shift+N");
    expect(read.theme).toBe("light");
  });
});

describe("the color theme a profile opens with", () => {
  it("is White for a new profile", () => {
    expect(DEFAULT_DESKTOP_SETTINGS.activeSkinId).toBe("white");
    expect(readDesktopSettings(new MemoryStorage()).activeSkinId).toBe("white");
  });

  // Default, Midnight and the first Paper were retired on 2026-09-27; a saved
  // choice of one opens on its successor instead of on whatever comes first.
  it.each([["default", "cloud"], ["midnight", "mist"], ["moss", "jade"], ["paper", "paper"], ["gia", "gia"]])("saved as %s, reads as %s", (saved, current) => {
    const storage = new MemoryStorage();
    storage.setItem("synchord.desktop.settings.v11", JSON.stringify({ ...configured(), activeSkinId: saved }));
    const settings = readDesktopSettings(storage);
    expect(settings.activeSkinId).toBe(current);
    expect(settings.distro).toBe("Ubuntu-24.04");
  });
});

describe("what an Agent is called", () => {
  const agents = [{ id: "codex" as const, name: "Codex" }, { id: "claude" as const, name: "Claude Code" }];
  const named = (agent: "codex" | "claude", alias: string) => ({ agent, alias }) as AgentPresentationPreference;
  it("is the person's alias, else the Agent's own name, else its id", () => {
    expect(nameForAgent([named("claude", " Clo ")], agents, "claude")).toBe("Clo");
    expect(nameForAgent([named("codex", "  ")], agents, "codex")).toBe("Codex");
    expect(nameForAgent([], [], "grok")).toBe("grok");
  });
});
