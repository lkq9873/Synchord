import type { AgentKind } from "./generated/AgentKind";
import { BUNDLED_AGENTD_PATH } from "./serviceSelection";
import { isLocale, type Locale } from "./i18n";
import { DEFAULT_SHORTCUTS, type ShortcutBindings, validShortcutBindings, withAddedShortcuts } from "./shortcuts";
import { DEFAULT_SKIN, currentSkinId } from "./skinPackages";
import {
  clampFileTreeWidth,
  clampRailWidth,
  clampTerminalHeight,
  cloneWorkbenchLayout,
  legacyWorkbenchLayout,
  legacyWorkbenchLayoutView,
  type LegacyWorkbenchLayout,
  type WorkbenchLayout,
  type WorkbenchPanelId,
} from "./workbenchLayout";
import { cleanFontName, UI_FONT_FAMILIES, type UiFontFamily } from "./uiFonts";

export type ThemePreference = "system" | "dark" | "light";
export type EffectiveTheme = "dark" | "light";
export type { UiFontFamily } from "./uiFonts";
export type MonoFontFamily = "system_mono" | "cascadia" | "consolas";
export type MotionPreference = "system" | "reduce" | "full";
export type DiffStyle = "color" | "markers" | "both";
export type AgentAccent = "default" | "blue" | "violet" | "orange" | "rose" | "cyan" | "green" | "yellow" | "red" | "teal" | "lime" | "slate";
export type AgentAvatarStyle = "glyph" | "initials" | "bitmap";
export type SoundPreference = "off" | "attention";
/**
 * The companions a session can wear.
 *
 * Delphine, Orbit and Sprout were removed; the
 * Neo mage set (frames from a 4x9 atlas) and Claude's first video companion
 * were retired on 2026-10-27 for Synchord's own character, who moves in video
 * (companionClips.ts). GPT joined her on 2026-10-28, the first of the five
 * Agents' characters whose clips are made, Gemini on 2026-11-08, Muse on
 * 2026-11-09, Grok later that day and Claude on 2026-11-10 (her new set: the
 * id her first video companion had, so one still stored wears her again).
 * The custom companion, an imported PNG atlas of that 4x9 shape and the last
 * companion played from frames, was removed: every
 * companion moves in video now.
 */
export type CompanionPet = "synchord" | "gpt" | "gemini" | "muse" | "grok" | "claude";

export const COMPANION_PETS: readonly CompanionPet[] = ["synchord", "gpt", "gemini", "muse", "grok", "claude"] as const;
/**
 * Everyone the picker shows, in the order the person drags them into: the companions to choose, and the characters whose clips are
 * still being made (companionProfiles.ts), shown with their art.
 */
export type CompanionPickerId = CompanionPet | "claude" | "gpt" | "gemini" | "grok" | "muse";
export const COMPANION_PICKER_IDS: readonly CompanionPickerId[] = ["synchord", "claude", "gpt", "gemini", "grok", "muse"] as const;
/**
 * Retired companions: one still stored is worn as Synchord, never a reason to
 * drop the rest of the settings. The Neo mages retired, and the
 * custom companion; an atlas once imported may still sit in
 * IndexedDB, which nothing reads any more.
 */
const RETIRED_PETS: readonly string[] = ["battle-mage", "enchantress", "summoner", "elemental-master", "witch", "custom"];

/**
 * How much of an Agent's work a conversation shows (after Claude desktop's transcript views): `normal` its steps
 * folded and no thinking; `thinking` each thought one grey line to open;
 * `verbose` every thought and every run of steps open.
 */
export type TranscriptView = "normal" | "thinking" | "verbose";
export const TRANSCRIPT_VIEWS: readonly TranscriptView[] = ["normal", "thinking", "verbose"] as const;

export interface AppearancePreferences {
  /** `uiFontCustom` is the font's name when the family is `custom`, and kept, unused, otherwise. */
  uiFontFamily: UiFontFamily; uiFontCustom: string; uiFontSize: number; codeFontFamily: MonoFontFamily; codeFontSize: number;
  terminalFontFamily: MonoFontFamily; terminalFontSize: number; motion: MotionPreference;
  pointerCursor: boolean; diffStyle: DiffStyle;
  /** The view a conversation opens in; one chosen in its menu is its own (transcriptViews.ts). */
  transcriptView: TranscriptView;
}
export interface AgentPresentationPreference { agent: AgentKind; alias: string; accent: AgentAccent; avatarStyle: AgentAvatarStyle }
export interface DesktopSettings {
  schemaVersion: 11; theme: ThemePreference; distro: string; agentdPath: string; layout: WorkbenchLayout;
  appearance: AppearancePreferences; shortcuts: ShortcutBindings; agentPresentation: AgentPresentationPreference[];
  locale: Locale; companionVisible: boolean; companionPet: CompanionPet; companionOrder: CompanionPickerId[]; companionSize: number; sound: SoundPreference; activeSkinId: string;
}
interface StorageLike { getItem(key: string): string | null; setItem(key: string, value: string): void; removeItem(key: string): void }

const SETTINGS_KEY = "synchord.desktop.settings.v11";
const PREVIOUS_KEYS = ["synchord.desktop.settings.v10", "synchord.desktop.settings.v9", "synchord.desktop.settings.v8", "synchord.desktop.settings.v7", "synchord.desktop.settings.v6", "synchord.desktop.settings.v5", "synchord.desktop.settings.v4", "synchord.desktop.settings.v3", "synchord.desktop.settings.v2", "synchord.desktop.settings.v1"];
const LEGACY_THEME_KEY = "synchord.theme";
const MAX_SERIALIZED_BYTES = 32 * 1024;
const AGENTS = new Set<string>(["grok", "muse", "codex", "claude", "antigravity"]);
/**
 * Agents removed from Synchord on 2026-09-23. Desktop data saved before then
 * can still name one; readers accept and drop that entry, because rejecting it
 * would throw away the whole record it sits in.
 */
export const REMOVED_AGENT_IDS: readonly string[] = ["copilot"];
const CURRENT_KEYS = ["schemaVersion", "theme", "distro", "agentdPath", "layout", "appearance", "shortcuts", "agentPresentation", "locale", "companionVisible", "companionPet", "companionOrder", "companionSize", "sound", "activeSkinId"] as const;
export const DEFAULT_APPEARANCE: AppearancePreferences = {
  uiFontFamily: "system", uiFontCustom: "", uiFontSize: 13, codeFontFamily: "system_mono", codeFontSize: 13,
  terminalFontFamily: "system_mono", terminalFontSize: 12, motion: "system", pointerCursor: true,
  diffStyle: "color", transcriptView: "thinking",
};
/**
 * The Typography card's fields, which its reset button puts back; motion,
 * diff emphasis, the transcript view and the pointer are the Display card's
 * and stay (Antigravity's settings copy review).
 */
export const DEFAULT_FONTS: Pick<AppearancePreferences, "uiFontFamily" | "uiFontCustom" | "uiFontSize" | "codeFontFamily" | "codeFontSize" | "terminalFontFamily" | "terminalFontSize"> = {
  uiFontFamily: DEFAULT_APPEARANCE.uiFontFamily, uiFontCustom: DEFAULT_APPEARANCE.uiFontCustom, uiFontSize: DEFAULT_APPEARANCE.uiFontSize,
  codeFontFamily: DEFAULT_APPEARANCE.codeFontFamily, codeFontSize: DEFAULT_APPEARANCE.codeFontSize,
  terminalFontFamily: DEFAULT_APPEARANCE.terminalFontFamily, terminalFontSize: DEFAULT_APPEARANCE.terminalFontSize,
};
export const DEFAULT_DESKTOP_SETTINGS: DesktopSettings = {
  schemaVersion: 11, theme: "system", distro: "", agentdPath: BUNDLED_AGENTD_PATH, layout: cloneWorkbenchLayout(),
  appearance: { ...DEFAULT_APPEARANCE }, shortcuts: { ...DEFAULT_SHORTCUTS }, agentPresentation: [],
  locale: "en", companionVisible: false, companionPet: "synchord", companionOrder: [...COMPANION_PICKER_IDS], companionSize: 120, sound: "off", activeSkinId: DEFAULT_SKIN.id,
};
function defaults(): DesktopSettings {
  return {
    ...DEFAULT_DESKTOP_SETTINGS, layout: cloneWorkbenchLayout(), appearance: { ...DEFAULT_APPEARANCE },
    shortcuts: { ...DEFAULT_SHORTCUTS }, agentPresentation: [],
  };
}
function storageOrUndefined(): StorageLike | undefined { try { return globalThis.localStorage; } catch { return undefined; } }
function bytes(value: string) { return new TextEncoder().encode(value).byteLength; }
function object(value: unknown): value is Record<string, unknown> { return Boolean(value) && typeof value === "object" && !Array.isArray(value); }
function exact(value: Record<string, unknown>, keys: readonly string[]) { return Object.keys(value).length === keys.length && Object.keys(value).every((key) => keys.includes(key)); }
function boundedString(value: unknown, maximum: number, empty: boolean): value is string { return typeof value === "string" && (empty || value.length > 0) && bytes(value) <= maximum; }

function validLegacyLayout(value: unknown): value is LegacyWorkbenchLayout {
  if (!object(value) || !exact(value, ["leftWidth", "rightWidth", "fileTreeWidth", "terminalHeight", "leftCollapsed", "rightCollapsed", "fileTreeCollapsed", "recentFilesCollapsed", "terminalCollapsed", "fileFocusMode"])) return false;
  return typeof value.leftWidth === "number" && clampRailWidth("left", value.leftWidth) === value.leftWidth
    && typeof value.rightWidth === "number" && clampRailWidth("right", value.rightWidth) === value.rightWidth
    && typeof value.fileTreeWidth === "number" && clampFileTreeWidth(value.fileTreeWidth) === value.fileTreeWidth
    && typeof value.terminalHeight === "number" && clampTerminalHeight(value.terminalHeight) === value.terminalHeight
    && ["leftCollapsed", "rightCollapsed", "fileTreeCollapsed", "recentFilesCollapsed", "terminalCollapsed", "fileFocusMode"].every((key) => typeof value[key] === "boolean");
}
function validLayout(value: unknown): value is WorkbenchLayout {
  if (!object(value) || !exact(value, ["panels", "preset"]) || !Array.isArray(value.panels) || value.panels.length !== 5 || (value.preset !== "default" && value.preset !== "file_focus")) return false;
  const expected = new Map<WorkbenchPanelId, { home: string; validate: (size: number) => boolean }>([
    ["navigation", { home: "left", validate: (size) => clampRailWidth("left", size) === size }],
    ["inspector", { home: "right", validate: (size) => clampRailWidth("right", size) === size }],
    ["file_tree", { home: "right", validate: (size) => clampFileTreeWidth(size) === size }],
    ["recent_files", { home: "right", validate: (size) => size === 0 }],
    ["terminal", { home: "bottom", validate: (size) => clampTerminalHeight(size) === size }],
  ]);
  const seen = new Set<string>();
  for (const candidate of value.panels) {
    if (!object(candidate) || !exact(candidate, ["id", "home", "size", "collapsed"]) || typeof candidate.id !== "string" || seen.has(candidate.id)) return false;
    const rule = expected.get(candidate.id as WorkbenchPanelId);
    if (!rule || candidate.home !== rule.home || typeof candidate.size !== "number" || !rule.validate(candidate.size) || typeof candidate.collapsed !== "boolean") return false;
    seen.add(candidate.id);
  }
  return seen.size === expected.size;
}
/**
 * What an appearance once held and no longer does. "Translucent navigation"
 * was removed on 2026-10-14: with no background picture it changed nothing,
 * and with one it hid more of it. A record saved before then still names it;
 * readers accept and drop the key, because refusing it would throw away the
 * whole record it sits in -- theme, layout, shortcuts and all.
 */
export const RETIRED_APPEARANCE_KEYS: readonly string[] = ["translucentSidebar"];
/**
 * An appearance as this version holds it, from one saved by any version.
 * Besides the retired keys: the interface fonts grew on 2026-10-14, when a
 * font's own name (`uiFontCustom`) joined the record -- absent from every
 * record saved before -- and "Humanist" left the list. It was Segoe UI by
 * name, which a person who chose it keeps as a font named by them. The
 * transcript view joined on 2026-11-18; a record from before opens in the
 * default one.
 */
function currentAppearance(value: unknown): unknown {
  if (!object(value)) return value;
  const kept: Record<string, unknown> = Object.fromEntries(Object.entries(value).filter(([key]) => !RETIRED_APPEARANCE_KEYS.includes(key)));
  if (!("uiFontCustom" in kept)) kept.uiFontCustom = "";
  if (!("transcriptView" in kept)) kept.transcriptView = DEFAULT_APPEARANCE.transcriptView;
  if (kept.uiFontFamily === "humanist") { kept.uiFontFamily = "custom"; kept.uiFontCustom = "Segoe UI"; }
  return kept;
}
function validAppearance(value: unknown): value is AppearancePreferences {
  if (!object(value) || !exact(value, ["uiFontFamily", "uiFontCustom", "uiFontSize", "codeFontFamily", "codeFontSize", "terminalFontFamily", "terminalFontSize", "motion", "pointerCursor", "diffStyle", "transcriptView"])) return false;
  return (UI_FONT_FAMILIES as readonly string[]).includes(value.uiFontFamily as string)
    && typeof value.uiFontCustom === "string" && cleanFontName(value.uiFontCustom) === value.uiFontCustom
    && Number.isInteger(value.uiFontSize) && (value.uiFontSize as number) >= 11 && (value.uiFontSize as number) <= 18
    && ["system_mono", "cascadia", "consolas"].includes(value.codeFontFamily as string)
    && Number.isInteger(value.codeFontSize) && (value.codeFontSize as number) >= 11 && (value.codeFontSize as number) <= 20
    && ["system_mono", "cascadia", "consolas"].includes(value.terminalFontFamily as string)
    && Number.isInteger(value.terminalFontSize) && (value.terminalFontSize as number) >= 10 && (value.terminalFontSize as number) <= 22
    && ["system", "reduce", "full"].includes(value.motion as string) && typeof value.pointerCursor === "boolean"
    && ["color", "markers", "both"].includes(value.diffStyle as string)
    && (TRANSCRIPT_VIEWS as readonly string[]).includes(value.transcriptView as string);
}
function validPresentation(value: unknown): value is AgentPresentationPreference[] {
  if (!Array.isArray(value) || value.length > 6) return false;
  const seen = new Set<string>();
  for (const item of value) {
    if (!object(item) || !exact(item, ["agent", "alias", "accent", "avatarStyle"]) || !(AGENTS.has(item.agent as string) || REMOVED_AGENT_IDS.includes(item.agent as string)) || seen.has(item.agent as string)
      || !boundedString(item.alias, 80, true) || !["default", "blue", "violet", "orange", "rose", "cyan", "green", "yellow", "red", "teal", "lime", "slate"].includes(item.accent as string)
      || !["glyph", "initials", "bitmap"].includes(item.avatarStyle as string)) return false;
    seen.add(item.agent as string);
  }
  return true;
}
function withPhase10Defaults<T extends { schemaVersion: number }>(value: T): DesktopSettings {
  const base = value as unknown as Omit<DesktopSettings, "schemaVersion" | "locale" | "companionVisible" | "companionPet" | "companionSize" | "sound" | "activeSkinId">;
  return {
    ...base,
    schemaVersion: 11,
    locale: "en",
    companionVisible: false,
    companionPet: "synchord",
    companionOrder: [...COMPANION_PICKER_IDS],
    companionSize: 120,
    sound: "off",
    activeSkinId: DEFAULT_SKIN.id,
  };
}
function validSkinId(value: unknown): value is string {
  return typeof value === "string" && /^[a-z0-9][a-z0-9_-]{0,47}$/.test(value);
}
function isCompanionPet(value: unknown): value is CompanionPet {
  return typeof value === "string" && (COMPANION_PETS as readonly string[]).includes(value);
}
/** A stored companion as it is worn now: a retired one becomes Synchord. */
function currentPet(value: unknown): unknown {
  return typeof value === "string" && RETIRED_PETS.includes(value) ? "synchord" : value;
}

/**
 * The order the picker shows, which the user sets by dragging.
 *
 * Repaired rather than refused. A stored order is the user's arrangement of
 * the companions there were when they last dragged one: a companion added
 * since goes first, where it is seen; one removed since drops out; a repeat
 * counts once; anything that is not a list is the declared order. Every
 * companion is listed exactly once, so none is hidden or drawn twice. Refused,
 * the order failed the whole document, and the first companion added after
 * someone had dragged one would have reset their theme, layout and shortcuts.
 */
function companionOrder(value: unknown): CompanionPickerId[] {
  const known = (id: unknown): id is CompanionPickerId => typeof id === "string" && (COMPANION_PICKER_IDS as readonly string[]).includes(id);
  const kept = Array.isArray(value) ? [...new Set(value.filter(known))] : [];
  return [...COMPANION_PICKER_IDS.filter((id) => !kept.includes(id)), ...kept];
}

/**
 * An earlier change removed Delphine, Orbit and Sprout. Anyone wearing one is moved to the
 * default companion (Neo Battle Mage then, Synchord since 2026-10-27) rather
 * than silently left pointing at a companion that no longer renders, and
 * everyone gains the declared picker order.
 */
function migrateV10(raw: string): DesktopSettings | undefined {
  if (bytes(raw) > MAX_SERIALIZED_BYTES) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    if (!object(value) || value.schemaVersion !== 10) return undefined;
    const candidate = {
      ...value,
      schemaVersion: 11,
      companionPet: isCompanionPet(currentPet(value.companionPet)) ? currentPet(value.companionPet) : "synchord",
      companionOrder: [...COMPANION_PICKER_IDS],
    };
    return parseCurrent(JSON.stringify(candidate));
  } catch { return undefined; }
}

function parseCurrent(raw: string): DesktopSettings | undefined {
  if (bytes(raw) > MAX_SERIALIZED_BYTES) return undefined;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!object(parsed) || !exact(parsed, CURRENT_KEYS) || parsed.schemaVersion !== 11) return undefined;
    const value: Record<string, unknown> = { ...parsed, companionPet: currentPet(parsed.companionPet), shortcuts: object(parsed.shortcuts) ? withAddedShortcuts(parsed.shortcuts) : parsed.shortcuts };
    const appearance = currentAppearance(value.appearance);
    if (!["system", "dark", "light"].includes(value.theme as string) || !boundedString(value.distro, 128, true) || !boundedString(value.agentdPath, 4096, false)
      || !validLayout(value.layout) || !validAppearance(appearance) || !validShortcutBindings(value.shortcuts) || !validPresentation(value.agentPresentation)
      || !isLocale(value.locale) || typeof value.companionVisible !== "boolean" || !isCompanionPet(value.companionPet)
      || !Number.isInteger(value.companionSize) || (value.companionSize as number) < 72 || (value.companionSize as number) > 160
      || (value.sound !== "off" && value.sound !== "attention") || !validSkinId(value.activeSkinId)) return undefined;
    const settings = value as unknown as DesktopSettings;
    // A retired built-in skin is saved as its successor from here on.
    return { ...settings, appearance, companionOrder: companionOrder(value.companionOrder), activeSkinId: currentSkinId(settings.activeSkinId), agentPresentation: settings.agentPresentation.filter((item) => !REMOVED_AGENT_IDS.includes(item.agent)) };
  } catch { return undefined; }
}
/**
 * Enter sends, and Mod+Enter breaks the line.
 *
 * Changing `DEFAULT_SHORTCUTS` alone would have done nothing for anyone who has
 * already used the app: their stored bindings are complete and valid, so the
 * new default is never consulted, and the change looks like it did not happen.
 * `insert_newline` is also a new command, and `validShortcutBindings` requires
 * the exact command set -- without this migration a v9 document would be
 * rejected outright and take the theme, layout and palette with it.
 *
 * A binding the user chose themselves is left alone: `send_or_steer` moves only
 * if it is still the old default. If the result collides -- something else was
 * bound to Mod+Enter by hand -- the shortcut table alone falls back to the
 * defaults rather than discarding the rest of the document.
 */
function migrateShortcutsV9(shortcuts: unknown): ShortcutBindings {
  const previous = (shortcuts && typeof shortcuts === "object" ? shortcuts : {}) as Record<string, string>;
  const candidate = withAddedShortcuts({
    ...previous,
    send_or_steer: previous.send_or_steer === "Mod+Enter" ? "Enter" : previous.send_or_steer,
    insert_newline: "Mod+Enter",
  });
  return validShortcutBindings(candidate) ? candidate : { ...DEFAULT_SHORTCUTS };
}

function migrateV9(raw: string): DesktopSettings | undefined {
  if (bytes(raw) > MAX_SERIALIZED_BYTES) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    const keys = CURRENT_KEYS.filter((key) => key !== "schemaVersion" && key !== "companionOrder");
    if (!object(value) || !exact(value, ["schemaVersion", ...keys]) || value.schemaVersion !== 9) return undefined;
    const candidate = { ...value, schemaVersion: 11, companionOrder: [...COMPANION_PICKER_IDS], shortcuts: migrateShortcutsV9(value.shortcuts) };
    return parseCurrent(JSON.stringify(candidate));
  } catch { return undefined; }
}

function migrateV8(raw: string): DesktopSettings | undefined {
  if (bytes(raw) > MAX_SERIALIZED_BYTES) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    const keys = ["schemaVersion", "theme", "distro", "agentdPath", "layout", "appearance", "shortcuts", "agentPresentation", "locale", "companionVisible", "sound", "activeSkinId"];
    if (!object(value) || !exact(value, keys) || value.schemaVersion !== 8) return undefined;
    const candidate = { ...value, schemaVersion: 11, companionPet: "synchord", companionOrder: [...COMPANION_PICKER_IDS], companionSize: 120, shortcuts: migrateShortcutsV9(value.shortcuts) };
    return parseCurrent(JSON.stringify(candidate));
  } catch { return undefined; }
}
function migrateV7(raw: string): DesktopSettings | undefined {
  if (bytes(raw) > MAX_SERIALIZED_BYTES) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    if (!object(value) || !exact(value, ["schemaVersion", "theme", "distro", "agentdPath", "layout", "appearance", "shortcuts", "agentPresentation"]) || value.schemaVersion !== 7) return undefined;
    const appearance = currentAppearance(value.appearance);
    if (!["system", "dark", "light"].includes(value.theme as string) || !boundedString(value.distro, 128, true) || !boundedString(value.agentdPath, 4096, false)
      || !validLayout(value.layout) || !validAppearance(appearance) || !validShortcutBindings(value.shortcuts) || !validPresentation(value.agentPresentation)) return undefined;
    return withPhase10Defaults({ ...value, appearance } as { schemaVersion: number } & Omit<DesktopSettings, "schemaVersion" | "locale" | "companionVisible" | "sound" | "activeSkinId">);
  } catch { return undefined; }
}
function migrateV6(raw: string): DesktopSettings | undefined {
  if (bytes(raw) > MAX_SERIALIZED_BYTES) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    if (!object(value) || !exact(value, ["schemaVersion", "theme", "distro", "agentdPath", "layout", "appearance", "shortcuts", "agentPresentation"]) || value.schemaVersion !== 6) return undefined;
    if (!["system", "dark", "light"].includes(value.theme as string) || !boundedString(value.distro, 128, true) || !boundedString(value.agentdPath, 4096, false)
      || !validLegacyLayout(value.layout) || !validAppearance(currentAppearance(value.appearance)) || !validShortcutBindings(value.shortcuts) || !validPresentation(value.agentPresentation)) return undefined;
    return withPhase10Defaults({ ...(value as unknown as Omit<DesktopSettings, "schemaVersion" | "layout" | "locale" | "companionVisible" | "sound" | "activeSkinId">), appearance: currentAppearance(value.appearance) as AppearancePreferences, schemaVersion: 7, layout: legacyWorkbenchLayout(value.layout) });
  } catch { return undefined; }
}
function migrate(raw: string, version: number): DesktopSettings | undefined {
  if (bytes(raw) > 16 * 1024) return undefined;
  try {
    const value: unknown = JSON.parse(raw);
    if (!object(value) || value.schemaVersion !== version || (value.theme !== "dark" && value.theme !== "light") || !boundedString(value.distro, 128, true) || !boundedString(value.agentdPath, 4096, false)) return undefined;
    const result = defaults(); result.theme = value.theme; result.distro = value.distro; result.agentdPath = value.agentdPath;
    if (version === 1) { if (!exact(value, ["schemaVersion", "theme", "distro", "agentdPath"])) return undefined; return result; }
    if (!exact(value, ["schemaVersion", "theme", "distro", "agentdPath", "layout"]) || !object(value.layout)) return undefined;
    const layout = value.layout;
    const keys = version === 2 ? ["leftWidth", "rightWidth", "leftCollapsed", "rightCollapsed"]
      : version === 3 ? ["leftWidth", "rightWidth", "fileTreeWidth", "leftCollapsed", "rightCollapsed", "fileTreeCollapsed", "recentFilesCollapsed"]
        : version === 4 ? ["leftWidth", "rightWidth", "fileTreeWidth", "terminalHeight", "leftCollapsed", "rightCollapsed", "fileTreeCollapsed", "recentFilesCollapsed", "terminalCollapsed"] : undefined;
    if (version === 5) { if (!validLegacyLayout(layout)) return undefined; result.layout = legacyWorkbenchLayout(layout); return result; }
    if (!keys || !exact(layout, keys)) return undefined;
    const candidate = version === 2
      ? { ...legacyWorkbenchLayoutView(result.layout), leftWidth: layout.leftWidth, leftCollapsed: layout.leftCollapsed, rightCollapsed: layout.rightCollapsed }
      : { ...legacyWorkbenchLayoutView(result.layout), ...layout };
    if (!validLegacyLayout(candidate)) return undefined;
    result.layout = legacyWorkbenchLayout(candidate); return result;
  } catch { return undefined; }
}
export function readDesktopSettings(storage = storageOrUndefined()): DesktopSettings {
  if (!storage) return defaults();
  try {
    const current = storage.getItem(SETTINGS_KEY); if (current) return parseCurrent(current) ?? defaults();
    for (let index = 0; index < PREVIOUS_KEYS.length; index += 1) {
      const raw = storage.getItem(PREVIOUS_KEYS[index]);
      if (!raw) continue;
      if (index === 0) return migrateV10(raw) ?? defaults();
      if (index === 1) return migrateV9(raw) ?? defaults();
      if (index === 2) return migrateV8(raw) ?? defaults();
      if (index === 3) return migrateV7(raw) ?? defaults();
      if (index === 4) return migrateV6(raw) ?? defaults();
      return migrate(raw, 10 - index) ?? defaults();
    }
    const legacy = storage.getItem(LEGACY_THEME_KEY); return { ...defaults(), theme: legacy === "light" ? "light" : legacy === "dark" ? "dark" : "system" };
  } catch { return defaults(); }
}
/**
 * Whether this desktop has kept settings before; it has not on a computer's
 * first start. Where storage cannot be read nothing can be told, and that is
 * not taken for a first start.
 */
export function desktopSettingsStored(storage = storageOrUndefined()): boolean {
  if (!storage) return true;
  try { return [SETTINGS_KEY, ...PREVIOUS_KEYS, LEGACY_THEME_KEY].some((key) => storage.getItem(key) !== null); } catch { return true; }
}
/** Parse stored preferences without replacing invalid input with defaults. */
export function parseStoredDesktopSettings(raw: string): DesktopSettings | undefined {
  try {
    const version = (JSON.parse(raw) as { schemaVersion?: number })?.schemaVersion;
    switch (version) {
      case 11: return parseCurrent(raw);
      case 10: return migrateV10(raw);
      case 9: return migrateV9(raw);
      case 8: return migrateV8(raw);
      case 7: return migrateV7(raw);
      case 6: return migrateV6(raw);
      default: return typeof version === "number" && version >= 1 && version <= 5 ? migrate(raw, version) : undefined;
    }
  } catch { return undefined; }
}
export function writeDesktopSettings(settings: DesktopSettings, storage = storageOrUndefined()): void {
  if (!storage) return;
  const current = parseCurrent(JSON.stringify({ ...settings, schemaVersion: 11 }));
  if (!current) throw new Error("Desktop settings exceed their strict 32 KiB schema boundary");
  // As read back: what a retired key or skin was accepted for is not written again.
  storage.setItem(SETTINGS_KEY, JSON.stringify(current)); for (const key of PREVIOUS_KEYS) storage.removeItem(key); storage.removeItem(LEGACY_THEME_KEY);
}
export function effectiveTheme(theme: ThemePreference, systemDark: boolean): EffectiveTheme { return theme === "system" ? systemDark ? "dark" : "light" : theme; }
export function presentationFor(preferences: AgentPresentationPreference[], agent: AgentKind): AgentPresentationPreference | undefined { return preferences.find((item) => item.agent === agent); }
/** What an Agent is called: the person's alias, else its own name, else its id (the companion's card said "codex"). */
export function nameForAgent(preferences: AgentPresentationPreference[], agents: readonly { id: AgentKind; name: string }[], agent: AgentKind): string {
  return presentationFor(preferences, agent)?.alias.trim() || agents.find((item) => item.id === agent)?.name || agent;
}
