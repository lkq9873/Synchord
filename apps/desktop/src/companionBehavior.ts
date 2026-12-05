/**
 * What the companion does by itself, and what it lets the person do from it. Four switches kept beside the desktop settings
 * rather than in them: that document's versioned schema would take a
 * migration for them. The companion window reads the same storage.
 */
export interface CompanionBehavior {
  /** Simple approvals answered, and replies sent, from the companion. */
  actions: boolean;
  /** A frame companion left alone walks a little. */
  wander: boolean;
  /** It says over its head what happened. */
  bubbles: boolean;
  /** From 23:00 to 07:00 it says only what waits for the person. */
  quietNight: boolean;
}

export const DEFAULT_COMPANION_BEHAVIOR: CompanionBehavior = { actions: true, wander: true, bubbles: true, quietNight: false };

const KEY = "synchord.companion.behavior.v1";

function storage(): Storage | undefined {
  try {
    return globalThis.localStorage;
  } catch {
    return undefined;
  }
}

export function readCompanionBehavior(from: Pick<Storage, "getItem"> | undefined = storage()): CompanionBehavior {
  try {
    const raw = from?.getItem(KEY);
    if (!raw || raw.length > 1024) return { ...DEFAULT_COMPANION_BEHAVIOR };
    const value: unknown = JSON.parse(raw);
    const saved = value && typeof value === "object" ? value as Record<string, unknown> : {};
    const pick = (key: keyof CompanionBehavior) => typeof saved[key] === "boolean" ? saved[key] as boolean : DEFAULT_COMPANION_BEHAVIOR[key];
    return { actions: pick("actions"), wander: pick("wander"), bubbles: pick("bubbles"), quietNight: pick("quietNight") };
  } catch {
    return { ...DEFAULT_COMPANION_BEHAVIOR };
  }
}

export function writeCompanionBehavior(next: CompanionBehavior, to: Pick<Storage, "setItem"> | undefined = storage()): void {
  try {
    to?.setItem(KEY, JSON.stringify(next));
  } catch {
    // Storage refused it: the switches hold for this window only.
  }
}

/** The hours a quiet companion keeps to what waits for the person. */
export function isQuietHour(now: number): boolean {
  const hour = new Date(now).getHours();
  return hour >= 23 || hour < 7;
}
