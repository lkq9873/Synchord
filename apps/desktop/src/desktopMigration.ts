import { currentDocument as currentAvatars, validDocument as validAvatars } from "./agentAvatars";
import { MIGRATION_RECONNECT_PAUSED } from "./connectionPreferences";
import { DesktopDataError } from "./desktopDataErrors";
import { DEFAULT_DESKTOP_SETTINGS, parseStoredDesktopSettings } from "./desktopSettings";
import { FOLLOW_UP_KEY } from "./followUp";
import { validDocument as validBackground } from "./localBackground";
import { validDocument as validProfile } from "./userProfile";
import { validDocument as validWorkflows } from "./namedWorkflows";
import { parse as parsePreviews } from "./previewGroups";
import { parse as parseRecent } from "./recentFiles";
import { validDocument as validRecipes } from "./sequentialRecipes";
import { validDocument as validRuns } from "./sequentialWorkflow";
import { validDocument as validSkins } from "./skinPackages";
import { currentLayouts, validTab } from "./terminalLayouts";
import { MAX_BOOKMARKS, PICTURE_MAX_BYTES, validBookmarkDocument } from "./webBookmarks";

export const MIGRATION_MAX_BYTES = 20 * 1024 * 1024;
/**
 * Set while records are being written, cleared when they all are.
 *
 * `applyMigration` restores the previous values itself when a write throws, so
 * the only way to end up half-imported is for the process to stop between two
 * writes -- a crash, a force-quit, a power loss. Nothing threw, so nothing
 * rolled back, and the profile is left as a mixture of two versions with no
 * sign that anything is wrong. The paused-reconnect flag cannot stand in for
 * this: a *successful* import sets it too.
 *
 * The backup is already on disk before the first write, so recovery only needs
 * to know that it should happen.
 */
export const MIGRATION_IN_PROGRESS = "synchord.migration.in-progress.v1";
const SETTINGS = "synchord.desktop.settings.v11";
const sized = (value: string) => new TextEncoder().encode(value).length;
const object = (value: unknown): value is Record<string, unknown> => Boolean(value) && typeof value === "object" && !Array.isArray(value);
const bounded = (value: unknown, max: number): value is string => typeof value === "string" && value.length <= max && !value.includes("\0");
type Validator = (value: unknown) => boolean;
/** A valid record as it is read now, without entries of things since removed. */
type Current = (value: never) => unknown;
/**
 * Saved terminal tasks were removed on 2026-09-23. Exports and backups made
 * before then can still carry their record, and a backup lists it among the
 * keys to remove, so the importer keeps accepting that shape until the
 * importer itself is retired.
 */
const SAVED_TASK_PRESETS = ["cargo_check", "cargo_test", "cargo_clippy", "desktop_test", "desktop_build", "desktop_lint"];
const validSavedTask: Validator = (value) => object(value) && typeof value.id === "string" && /^cmd-\d+$/.test(value.id)
  && bounded(value.name, 40) && value.name.length >= 1 && SAVED_TASK_PRESETS.includes(value.preset as string);
/**
 * Records nothing reads any more. Exports and backups made before their
 * retirement still carry them, or name them among the keys to remove, so they
 * are accepted -- but never exported, never written by an import, and cleared
 * from a profile that still holds them.
 */
const RETIRED: Record<string, [number, Validator]> = {
  // Retired on 2026-09-24: the host the last connection used.
  "synchord.last-connected-host.v1": [8192, (value) => object(value) && Object.keys(value).length === 2 && bounded(value.distro, 128) && bounded(value.agentdPath, 4096) && value.agentdPath.length > 0],
  "synchord.terminal.commandProfiles.v1": [8192, (value) => object(value) && Object.keys(value).length === 2 && value.version === 1 && Array.isArray(value.profiles) && value.profiles.length <= 16 && value.profiles.every(validSavedTask)],
};
export const RETIRED_KEYS = Object.keys(RETIRED);
const SCHEMAS: Record<string, [number, Validator, Current?]> = {
  // A removed Agent's avatar is left behind.
  "synchord.desktop.avatars.v1": [2 * 1024 * 1024, validAvatars, currentAvatars],
  "synchord.desktop.background.v1": [3_500_000, validBackground],
  "synchord.desktop.profile.v1": [768 * 1024, validProfile],
  "synchord.skin.packages.v1": [64 * 1024, validSkins],
  "synchord.named.workflows.v1": [64 * 1024, validWorkflows],
  "synchord.sequential.recipes.v1": [64 * 1024, validRecipes],
  "synchord.sequential.runs.v1": [64 * 1024, validRuns],
  "synchord.desktop.recent-files.v1": [64 * 1024, (value) => Boolean(parseRecent(JSON.stringify(value)))],
  // Added 2026-10-24: bookmarks had been left out of every export.
  "synchord.desktop.bookmarks.v1": [MAX_BOOKMARKS * (PICTURE_MAX_BYTES + 4 * 1024), validBookmarkDocument],
  "synchord.desktop.preview-groups.v1": [64 * 1024, (value) => Boolean(parsePreviews(JSON.stringify(value)))],
  // A retired task tab is left behind.
  "synchord.terminal.layouts.v1": [64 * 1024, (value) => {
    if (!object(value) || Object.keys(value).length !== 2 || value.version !== 1 || !object(value.sessions) || Object.keys(value.sessions).length > 64) return false;
    return Object.entries(value.sessions).every(([id, entry]) => {
      if (!id || id.length > 200 || !object(entry) || !Array.isArray(entry.tabs) || entry.tabs.length > 4 || !entry.tabs.every(validTab)) return false;
      const ids = new Set(entry.tabs.map((tab) => tab.id));
      return ids.size === entry.tabs.length && Object.keys(entry).every((key) => ["tabs", "activeId", "splitId"].includes(key))
        && (entry.activeId === undefined || ids.has(entry.activeId as string))
        && (entry.splitId === undefined || (ids.has(entry.splitId as string) && entry.splitId !== entry.activeId));
    });
  }, currentLayouts],
};
export const MIGRATION_KEYS = [SETTINGS, ...Array.from({ length: 10 }, (_, i) => `synchord.desktop.settings.v${10 - i}`), "synchord.theme", FOLLOW_UP_KEY, ...Object.keys(SCHEMAS)];
export interface MigrationDocument {
  format: "synchord.desktop.migration"; version: 1; createdAt: string;
  source: string; entries: { key: string; value: string }[];
  /** A backup also records which known keys did not exist before import. */
  removeKeys?: string[];
}
export interface MigrationPlan {
  document: MigrationDocument;
  skipped: string[];
  /** Retired records the file carried: accepted, not imported. */
  retired: string[];
  /**
   * The file carried a custom companion's atlas, as an export or backup made
   * before custom companions were removed does: it
   * is imported without the atlas, and says so. One stored here is left in
   * IndexedDB, which nothing reads any more.
   */
  customPetLeftOut: boolean;
}
export interface MigrationIO {
  storage: Pick<Storage, "getItem" | "setItem" | "removeItem">;
  saveBackup(document: MigrationDocument): Promise<void>;
  /** The backup the last import took, which recovery reads back. */
  readBackup(): Promise<MigrationDocument | undefined>;
}

function safeShape(value: unknown, depth = 0): boolean {
  if (depth > 32) return false;
  if (!value || typeof value !== "object") return true;
  return Object.entries(value).every(([key, child]) => !["__proto__", "constructor", "prototype"].includes(key) && safeShape(child, depth + 1));
}

/** A record as it is written: the current settings, a current record as it is read now, or nothing for a retired or invalid one. */
function normalize(key: string, raw: string): { key: string; value: string } | "retired" | undefined {
  if (key === "synchord.theme" && ["light", "dark"].includes(raw)) {
    return { key: SETTINGS, value: JSON.stringify({ ...DEFAULT_DESKTOP_SETTINGS, theme: raw }) };
  }
  // Settings → General's follow-up default, kept as its bare word
  // apart from the settings record; added to the export 2026-10-24.
  if (key === FOLLOW_UP_KEY) return raw === "queue" || raw === "steer" ? { key, value: raw } : undefined;
  if (/^synchord\.desktop\.settings\.v(?:[1-9]|10|11)$/.test(key)) {
    if (sized(raw) > 32768) return undefined;
    const parsed = parseStoredDesktopSettings(raw);
    return parsed ? { key: SETTINGS, value: JSON.stringify(parsed) } : undefined;
  }
  const retired = Object.hasOwn(RETIRED, key);
  const schema = retired ? RETIRED[key] : Object.hasOwn(SCHEMAS, key) ? SCHEMAS[key] : undefined;
  if (!schema || sized(raw) > schema[0]) return undefined;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!safeShape(parsed) || !schema[1](parsed)) return undefined;
    if (retired) return "retired";
    const current = schema[2];
    return { key, value: JSON.stringify(current ? current(parsed as never) : parsed) };
  } catch { return undefined; }
}

/** Validate every imported record with its owning feature's schema. */
export function inspectMigration(raw: string): MigrationPlan {
  if (sized(raw) > MIGRATION_MAX_BYTES) throw new DesktopDataError("tooLarge");
  let input: unknown;
  try { input = JSON.parse(raw); } catch { throw new DesktopDataError("invalidJson"); }
  if (!object(input) || input.format !== "synchord.desktop.migration" || input.version !== 1
    || !bounded(input.source, 512) || !bounded(input.createdAt, 64) || !Array.isArray(input.entries) || input.entries.length > 64) throw new DesktopDataError("unsupported");
  if (input.removeKeys !== undefined && (!Array.isArray(input.removeKeys) || input.removeKeys.length > 64
    || !input.removeKeys.every((key) => typeof key === "string" && (MIGRATION_KEYS.includes(key) || RETIRED_KEYS.includes(key))))) throw new DesktopDataError("unsupported");
  const removeKeys = input.removeKeys === undefined ? undefined : [...new Set(input.removeKeys as string[])];
  const entries = new Map<string, { key: string; value: string }>();
  const seen = new Set<string>(); const skipped: string[] = []; const retired: string[] = [];
  const rank = (item: unknown) => object(item) && typeof item.key === "string" ? Number(item.key.match(/^synchord\.desktop\.settings\.v(\d+)$/)?.[1] ?? 0) : 0;
  for (const item of [...input.entries].sort((a, b) => rank(b) - rank(a))) {
    if (!object(item) || !bounded(item.key, 128) || typeof item.value !== "string") { skipped.push("$invalidEntry"); continue; }
    if (seen.has(item.key)) throw new DesktopDataError("duplicates");
    seen.add(item.key);
    const entry = normalize(item.key, item.value);
    if (entry === "retired") { retired.push(item.key); continue; }
    if (!entry) { skipped.push(item.key); continue; }
    // The current settings record wins over any retained older schema.
    if (entries.has(entry.key)) { skipped.push(item.key); continue; }
    entries.set(entry.key, entry);
  }
  // A custom companion's atlas is left out whatever it holds; `null` said
  // the file had none.
  const customPetLeftOut = input.customPet !== undefined && input.customPet !== null;
  // Retired records alone, or a custom companion alone, are nothing to import.
  if (entries.size === 0 && !removeKeys?.length) throw new DesktopDataError("empty");
  // A normalized current settings record takes precedence over an old backup's
  // tombstone for that key. Remove first, then write the validated records.
  return { document: { format: "synchord.desktop.migration", version: 1, createdAt: input.createdAt, source: input.source, entries: [...entries.values()], ...(removeKeys ? { removeKeys: removeKeys.filter((key) => !entries.has(key)) } : {}) }, skipped, retired, customPetLeftOut };
}

/** Clear retired records from a profile that still holds them. */
export function clearRetiredDesktopData(storage: Pick<Storage, "getItem" | "removeItem">): number {
  let cleared = 0;
  for (const key of RETIRED_KEYS) {
    try {
      if (storage.getItem(key) !== null) { storage.removeItem(key); cleared += 1; }
    } catch { /* A profile without storage has nothing to clear. */ }
  }
  return cleared;
}

/** The same, for whatever storage this page has. */
export function clearRetiredDesktopDataHere(): number {
  try { return clearRetiredDesktopData(localStorage); } catch { return 0; }
}

export async function exportMigration(io: MigrationIO, source: string): Promise<MigrationPlan> {
  const document: MigrationDocument = { format: "synchord.desktop.migration", version: 1, createdAt: new Date().toISOString(), source,
    entries: MIGRATION_KEYS.flatMap((key) => { const value = io.storage.getItem(key); return value === null ? [] : [{ key, value }]; }) };
  return inspectMigration(JSON.stringify(document));
}

/** Back up before writing; restore exact prior values if any write fails. */
export async function applyMigration(plan: MigrationPlan, io: MigrationIO): Promise<{ changed: number; backup: MigrationDocument }> {
  const checked = inspectMigration(JSON.stringify(plan.document)).document;
  // A retired record the profile still holds is cleared with the import.
  const stale = RETIRED_KEYS.filter((key) => io.storage.getItem(key) !== null && !checked.removeKeys?.includes(key));
  const keys = [...new Set([...checked.entries.map((entry) => entry.key), ...checked.removeKeys ?? [], ...stale, MIGRATION_RECONNECT_PAUSED])];
  const old = keys.map((key) => ({ key, value: io.storage.getItem(key) }));
  const backup: MigrationDocument = { format: "synchord.desktop.migration", version: 1, createdAt: new Date().toISOString(), source: "Before desktop data import",
    entries: MIGRATION_KEYS.flatMap((key) => { const value = io.storage.getItem(key); return value === null ? [] : [{ key, value }]; }),
    removeKeys: MIGRATION_KEYS.filter((key) => io.storage.getItem(key) === null) };
  const hasChanges = stale.length > 0 || checked.entries.some(({ key, value }) => io.storage.getItem(key) !== value)
    || checked.removeKeys?.some((key) => io.storage.getItem(key) !== null);
  if (!hasChanges) return { changed: 0, backup };
  await io.saveBackup(backup);
  let changed = 0;
  try {
    // Pause before importing connection identity, including interrupted writes.
    io.storage.setItem(MIGRATION_RECONNECT_PAUSED, "true");
    // After the backup, before the first record: a marker left behind is the
    // only evidence an interrupted import ever happened.
    io.storage.setItem(MIGRATION_IN_PROGRESS, JSON.stringify({ startedAt: backup.createdAt, source: checked.source }));
    for (const key of [...checked.removeKeys ?? [], ...stale]) {
      if (io.storage.getItem(key) !== null) { io.storage.removeItem(key); changed += 1; }
    }
    for (const { key, value } of checked.entries) {
      if (io.storage.getItem(key) !== value) { io.storage.setItem(key, value); changed += 1; }
    }
    io.storage.removeItem(MIGRATION_IN_PROGRESS);
    return { changed, backup };
  } catch (error) {
    try {
      for (const { key, value } of old) { if (value === null) io.storage.removeItem(key); else io.storage.setItem(key, value); }
      // A completed rollback is not an interrupted import. A failed one is, and
      // leaves the marker so the next launch still offers to recover.
      io.storage.removeItem(MIGRATION_IN_PROGRESS);
    } catch {
      throw new DesktopDataError("rollbackIncomplete", { cause: error });
    }
    throw new DesktopDataError("importRestored", { cause: error });
  }
}

async function backupStore(mode: IDBTransactionMode, run: (store: IDBObjectStore) => IDBRequest): Promise<unknown> {
  return await new Promise((resolve, reject) => {
    const request = indexedDB.open("synchord.desktop.migration", 1);
    request.onupgradeneeded = () => request.result.createObjectStore("backups");
    request.onerror = () => reject(new DesktopDataError("backupUnavailable"));
    request.onsuccess = () => {
      const db = request.result; const transaction = db.transaction("backups", mode);
      const operation = run(transaction.objectStore("backups")); let result: unknown;
      operation.onsuccess = () => { result = operation.result; };
      transaction.oncomplete = () => { db.close(); resolve(result); };
      transaction.onabort = transaction.onerror = () => { db.close(); reject(new DesktopDataError("backupWrite")); };
    };
  });
}
export function browserMigrationIO(): MigrationIO {
  return { storage: localStorage,
    saveBackup: async (document) => { await backupStore("readwrite", (store) => store.put(document, "latest")); },
    readBackup: readMigrationBackup };
}
export interface InterruptedMigration { startedAt: string; source: string; }

/**
 * The same question, asked of whatever storage this page happens to have.
 *
 * Components read it while rendering, and a render can happen where there is no
 * `localStorage` at all -- server-rendered markup in a test, a page with site
 * data blocked. Touching the global there throws before any guard inside the
 * reader can run, so the guard has to be here.
 */
export function interruptedMigrationHere(): InterruptedMigration | undefined {
  try {
    return interruptedMigration(localStorage);
  } catch {
    return undefined;
  }
}

/** What the last import was doing when it stopped, if it never finished. */
export function interruptedMigration(storage: Pick<Storage, "getItem">): InterruptedMigration | undefined {
  let raw: string | null;
  try { raw = storage.getItem(MIGRATION_IN_PROGRESS); } catch { return undefined; }
  if (raw === null) return undefined;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!object(parsed) || !bounded(parsed.startedAt, 64) || !bounded(parsed.source, 512)) return undefined;
    return { startedAt: parsed.startedAt, source: parsed.source };
  } catch {
    // A marker nobody can read still means an import was interrupted, which is
    // the part that matters; the description is decoration.
    return { startedAt: "", source: "" };
  }
}

/**
 * Put the profile back the way it was before the import that never finished.
 *
 * The backup is a migration document with tombstones for the keys that did not
 * exist, so applying it restores absences as well as values. It is deliberately
 * **not** overwritten while doing so: a recovery that replaced the good backup
 * with the half-imported state would work once and never again, and a user who
 * interrupts the recovery too would have nothing left to return to.
 */
export async function recoverInterruptedMigration(io: MigrationIO): Promise<{ changed: number }> {
  const backup = await io.readBackup();
  if (!backup) throw new DesktopDataError("noBackup");
  const plan = inspectMigration(JSON.stringify(backup));
  const { changed } = await applyMigration(plan, { ...io, saveBackup: async () => undefined });
  io.storage.removeItem(MIGRATION_IN_PROGRESS);
  return { changed };
}

export async function readMigrationBackup(): Promise<MigrationDocument | undefined> {
  return await backupStore("readonly", (store) => store.get("latest")) as MigrationDocument | undefined;
}
