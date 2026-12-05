export const SHORTCUT_COMMANDS = [
  { id: "new_session", label: "New session", group: "Sessions", defaultChord: "Mod+N", scope: "global" },
  { id: "settings", label: "Open Settings", group: "Workbench", defaultChord: "Mod+Comma", scope: "global" },
  { id: "toggle_left_panel", label: "Toggle navigation", group: "Workbench", defaultChord: "Mod+Shift+L", scope: "outside_input" },
  { id: "toggle_right_panel", label: "Toggle right dock", group: "Workbench", defaultChord: "Mod+Shift+R", scope: "outside_input" },
  { id: "show_files", label: "Show Files", group: "Workbench", defaultChord: "Mod+Alt+F", scope: "outside_input" },
  // The id is older than what it does: file focus became the full view of any
  // panel tab. Kept, because stored bindings name it.
  { id: "toggle_file_focus", label: "Toggle full view", group: "Workbench", defaultChord: "Mod+Shift+Enter", scope: "outside_input" },
  { id: "toggle_terminal", label: "Toggle terminal", group: "Workbench", defaultChord: "Mod+Backquote", scope: "outside_input" },
  { id: "quick_file", label: "Quick file search", group: "Navigation", defaultChord: "Mod+P", scope: "outside_input" },
  { id: "show_activity", label: "Show Activity", group: "Navigation", defaultChord: "Mod+Shift+A", scope: "outside_input" },
  { id: "show_health", label: "Show Agent health", group: "Navigation", defaultChord: "Mod+Shift+H", scope: "outside_input" },
  { id: "previous_session", label: "Previous session", group: "Sessions", defaultChord: "Mod+Alt+ArrowUp", scope: "outside_input" },
  { id: "next_session", label: "Next session", group: "Sessions", defaultChord: "Mod+Alt+ArrowDown", scope: "outside_input" },
  // Normal, Thinking, Verbose and round again, as Claude desktop's Ctrl+O does. Global because the reader's focus is
  // usually in the composer; a terminal keeps its own Ctrl+O.
  { id: "cycle_transcript_view", label: "Cycle transcript view", group: "Sessions", defaultChord: "Mod+O", scope: "global" },
  // Enter sends and Mod+Enter breaks the line, which is the pairing the user
  // asked for and the one every chat surface they also use already has. Both
  // are composer-scoped and both are rebindable, so the pair stays visible in
  // Settings rather than being a hidden rule inside the textarea.
  { id: "send_or_steer", label: "Send or steer", group: "Conversation", defaultChord: "Enter", scope: "composer" },
  { id: "insert_newline", label: "New line in composer", group: "Conversation", defaultChord: "Mod+Enter", scope: "composer" },
  { id: "stop_turn", label: "Stop active turn", group: "Conversation", defaultChord: "Mod+Shift+Backspace", scope: "global" },
] as const;

export type ShortcutCommandId = typeof SHORTCUT_COMMANDS[number]["id"];
export type ShortcutBindings = Record<ShortcutCommandId, string>;

export const DEFAULT_SHORTCUTS = Object.fromEntries(
  SHORTCUT_COMMANDS.map((command) => [command.id, command.defaultChord]),
) as ShortcutBindings;

const KEYS: Record<string, string> = {
  "`": "Backquote", ArrowDown: "ArrowDown", ArrowUp: "ArrowUp", Backspace: "Backspace",
  ",": "Comma", Enter: "Enter", Escape: "Escape", " ": "Space",
};

function normalizedKey(value: string): string {
  if (KEYS[value]) return KEYS[value];
  if (value.length === 1) return value.toUpperCase();
  return value;
}

export function normalizeShortcutChord(chord: string): string | undefined {
  const parts = chord.split("+").map((part) => part.trim()).filter(Boolean);
  const key = parts.pop();
  if (!key) return undefined;
  const modifiers = new Set(parts.map((part) => part.toLocaleLowerCase()));
  if ([...modifiers].some((part) => !["mod", "ctrl", "alt", "shift"].includes(part))) return undefined;
  const ordered = [
    modifiers.has("mod") ? "Mod" : undefined,
    modifiers.has("ctrl") ? "Ctrl" : undefined,
    modifiers.has("alt") ? "Alt" : undefined,
    modifiers.has("shift") ? "Shift" : undefined,
  ].filter((part): part is string => Boolean(part));
  const normalized = normalizedKey(key);
  if (["Control", "Meta", "Alt", "Shift"].includes(normalized)) return undefined;
  return [...ordered, normalized].join("+");
}

export function shortcutChordFromEvent(event: KeyboardEvent | React.KeyboardEvent): string | undefined {
  // A keystroke the input method is still consuming is not a shortcut.
  //
  // Reported from use, and caused by an earlier change: once Enter sent, the Enter that
  // *accepts an IME candidate* sent too. Typing Chinese produced one message
  // split into two -- the first Enter shipped whatever was already committed,
  // the second shipped the rest. Mod+Enter never had this problem because no
  // input method claims a modified Enter.
  //
  // `keyCode === 229` is the same condition for the browsers that report the
  // composition through the legacy field instead of `isComposing`.
  if (composing(event)) return undefined;
  if (["Control", "Meta", "Alt", "Shift"].includes(event.key)) return undefined;
  const parts = [event.metaKey || event.ctrlKey ? "Mod" : undefined, event.altKey ? "Alt" : undefined, event.shiftKey ? "Shift" : undefined]
    .filter((part): part is string => Boolean(part));
  return normalizeShortcutChord([...parts, normalizedKey(event.key)].join("+"));
}

/** True while an input method is still composing this keystroke. */
export function composing(event: KeyboardEvent | React.KeyboardEvent): boolean {
  const native = event as { isComposing?: boolean; keyCode?: number };
  return Boolean(native.isComposing) || native.keyCode === 229;
}

export function validShortcutBindings(value: unknown): value is ShortcutBindings {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const bindings = value as Record<string, unknown>;
  if (Object.keys(bindings).length !== SHORTCUT_COMMANDS.length) return false;
  const chords = new Set<string>();
  for (const command of SHORTCUT_COMMANDS) {
    const chord = bindings[command.id];
    if (typeof chord !== "string" || chord.length > 64 || normalizeShortcutChord(chord) !== chord || chords.has(chord)) return false;
    chords.add(chord);
  }
  return Object.keys(bindings).every((id) => SHORTCUT_COMMANDS.some((command) => command.id === id));
}

/**
 * A stored table with every command added since it was saved. A table must
 * name the exact commands to be valid, so one saved before a command joined
 * would refuse the whole settings document, theme and layout with it. The
 * person's own chords stay: where one of them already holds the new command's
 * default, the command takes the first free chord on the same key.
 */
export function withAddedShortcuts(stored: Record<string, unknown>): Record<string, unknown> {
  const table = { ...stored };
  const taken = new Set(Object.values(stored));
  for (const command of SHORTCUT_COMMANDS) {
    if (command.id in table) continue;
    const key = command.defaultChord.split("+").at(-1);
    const chord = [command.defaultChord, `Mod+Shift+${key}`, `Mod+Alt+${key}`, `Mod+Alt+Shift+${key}`].find((candidate) => !taken.has(candidate));
    if (!chord) continue;
    table[command.id] = chord;
    taken.add(chord);
  }
  return table;
}

export function shortcutConflict(bindings: ShortcutBindings, commandId: ShortcutCommandId, chord: string): ShortcutCommandId | undefined {
  return SHORTCUT_COMMANDS.find((command) => command.id !== commandId && bindings[command.id] === chord)?.id;
}

export function commandForKeyboardEvent(event: KeyboardEvent, bindings: ShortcutBindings, composer: boolean): ShortcutCommandId | undefined {
  const chord = shortcutChordFromEvent(event);
  if (!chord) return undefined;
  const command = SHORTCUT_COMMANDS.find((candidate) => bindings[candidate.id] === chord);
  if (!command) return undefined;
  const target = event.target as { closest?: (selector: string) => unknown } | null;
  const input = Boolean(target?.closest?.("input, textarea, select, [contenteditable=true]"));
  if (command.scope === "composer" && !composer) return undefined;
  if (command.scope === "outside_input" && input) return undefined;
  return command.id;
}

/** How a chord reads to a person: the stored form names keys by code. */
export function displayChord(chord: string): string {
  return chord
    .replaceAll("Mod", "Ctrl")
    .replaceAll("Comma", ",")
    .replaceAll("Backquote", "`")
    .replaceAll("ArrowUp", "↑")
    .replaceAll("ArrowDown", "↓");
}
