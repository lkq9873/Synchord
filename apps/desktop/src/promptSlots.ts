/**
 * Ten prompts the person keeps, Synchord's own and every Agent's alike (`/presets` opens ten slots in the `/` menu, after
 * Codex CLI's `/presets`). Kept on this computer, beside the profile: the
 * same ten whichever side's service a conversation runs on.
 */
export interface PromptSlot {
  /** A short name; the text's first line stands in without one. */
  name: string;
  text: string;
}

/** Ten, filled or empty, numbered 1 to 9 and 0 as the keys that choose them. */
export type PromptSlots = (PromptSlot | null)[];

export const SLOT_COUNT = 10;
export const SLOT_NAME_MAX = 40;
export const SLOT_TEXT_MAX = 8000;
const SLOTS_KEY = "synchord.desktop.promptSlots.v1";

// eslint-disable-next-line no-control-regex
const NAME_CONTROL = /[\u0000-\u001f\u007f]/;

function storageOrUndefined(): Storage | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

export const emptySlots = (): PromptSlots => Array.from({ length: SLOT_COUNT }, () => null);

/** The key that chooses a slot: 1 to 9, then 0 for the tenth. */
export const slotKey = (index: number): string => String((index + 1) % SLOT_COUNT);

/** The slot a digit key chooses. */
export const slotOfKey = (key: string): number | undefined => /^[0-9]$/.test(key) ? (Number(key) + SLOT_COUNT - 1) % SLOT_COUNT : undefined;

export function validSlot(value: unknown): value is PromptSlot {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const { name, text } = value as Record<string, unknown>;
  return Object.keys(value).every((key) => key === "name" || key === "text")
    && typeof name === "string" && name.length <= SLOT_NAME_MAX && !NAME_CONTROL.test(name)
    && typeof text === "string" && text.trim().length > 0 && text.length <= SLOT_TEXT_MAX;
}

/** The ten as kept, or ten empty ones; a slot that does not read is left empty. */
export function readPromptSlots(): PromptSlots {
  try {
    const parsed: unknown = JSON.parse(storageOrUndefined()?.getItem(SLOTS_KEY) ?? "null");
    if (!parsed || typeof parsed !== "object" || (parsed as { schemaVersion?: unknown }).schemaVersion !== 1) return emptySlots();
    const slots = (parsed as { slots?: unknown }).slots;
    if (!Array.isArray(slots)) return emptySlots();
    return emptySlots().map((_, index) => validSlot(slots[index]) ? slots[index] as PromptSlot : null);
  } catch {
    return emptySlots();
  }
}

/** Whether the ten were kept. */
export function writePromptSlots(slots: PromptSlots): boolean {
  const storage = storageOrUndefined();
  if (!storage || slots.length !== SLOT_COUNT || !slots.every((slot) => slot === null || validSlot(slot))) return false;
  try {
    storage.setItem(SLOTS_KEY, JSON.stringify({ schemaVersion: 1, slots }));
    return true;
  } catch {
    return false;
  }
}

/** What a slot is called in the menu: its name, or its text's first line. */
export function slotTitle(slot: PromptSlot): string {
  return slot.name.trim() || slot.text.trim().split("\n", 1)[0];
}
