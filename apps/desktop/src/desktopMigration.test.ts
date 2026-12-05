// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { applyMigration, clearRetiredDesktopData, exportMigration, inspectMigration, interruptedMigration, MIGRATION_IN_PROGRESS, recoverInterruptedMigration, RETIRED_KEYS, type MigrationDocument, type MigrationIO } from "./desktopMigration";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import { connectionEstablished, MIGRATION_RECONNECT_PAUSED } from "./connectionPreferences";
import { readFollowUp } from "./followUp";
import { readBookmarks } from "./webBookmarks";

const settingsKey = "synchord.desktop.settings.v11";
const data = (entries: MigrationDocument["entries"]): MigrationDocument => ({ format: "synchord.desktop.migration", version: 1, source: "Test Tauri profile", createdAt: "2026-09-17T00:00:00Z", entries });
const settings = (theme: string) => ({ key: settingsKey, value: JSON.stringify({ ...DEFAULT_DESKTOP_SETTINGS, theme }) });
const recent = { key: "synchord.desktop.recent-files.v1", value: JSON.stringify({ schemaVersion: 1, sessions: [] }) };
function io(): MigrationIO & { saved?: MigrationDocument } {
  const target: MigrationIO & { saved?: MigrationDocument } = {
    storage: localStorage,
    saveBackup: vi.fn(async (document: MigrationDocument) => { target.saved = document; }),
    readBackup: vi.fn(async () => target.saved),
  };
  return target;
}
beforeEach(() => localStorage.clear());
describe("desktop profile migration", () => {
  it("round trips valid settings, excludes unknown credentials and reports invalid records", async () => {
    localStorage.setItem(settingsKey, settings("dark").value);
    localStorage.setItem("secret", "never exported");
    localStorage.setItem("synchord.skin.packages.v1", '{"schemaVersion":1,"packages":[{}]}');
    const plan = await exportMigration(io(), "source");
    expect(plan.document.entries).toEqual([settings("dark")]);
    expect(plan.skipped).toEqual(["synchord.skin.packages.v1"]);
    expect(JSON.stringify(plan)).not.toContain("never exported");
  });
  it("refuses an empty or wrong-profile export and ambiguous duplicate records", async () => {
    await expect(exportMigration(io(), "empty")).rejects.toMatchObject({ issue: "empty" });
    expect(() => inspectMigration(JSON.stringify(data([settings("dark"), settings("light")])))).toThrow("duplicates");
  });
  it("backs up before mutation, remains idempotent and pauses automatic reconnection", async () => {
    localStorage.setItem(settingsKey, settings("light").value);
    const target = io();
    target.saveBackup = vi.fn(async (backup: MigrationDocument) => {
      expect(backup.entries.find((entry) => entry.key === settingsKey)?.value).toBe(settings("light").value);
      expect(localStorage.getItem(settingsKey)).toBe(settings("light").value);
    });
    const plan = inspectMigration(JSON.stringify(data([settings("dark")])));
    expect((await applyMigration(plan, target)).changed).toBe(1);
    expect(localStorage.getItem(settingsKey)).toBe(settings("dark").value);
    expect((await applyMigration(plan, io())).changed).toBe(0);
    expect(localStorage.getItem(MIGRATION_RECONNECT_PAUSED)).toBe("true");
    connectionEstablished(); expect(localStorage.getItem(MIGRATION_RECONNECT_PAUSED)).toBeNull();
  });
  it("does not change data when the backup cannot commit", async () => {
    localStorage.setItem(settingsKey, settings("light").value);
    const target = io(); target.saveBackup = vi.fn(async () => { throw new Error("Disk full"); });
    await expect(applyMigration(inspectMigration(JSON.stringify(data([settings("dark")]))), target)).rejects.toThrow("Disk full");
    expect(localStorage.getItem(settingsKey)).toBe(settings("light").value);
  });
  it("restores earlier writes and connection state if a later write fails", async () => {
    localStorage.setItem(settingsKey, settings("light").value);
    const target = io(); let fail = true;
    target.storage = { getItem: (key) => localStorage.getItem(key), removeItem: (key) => localStorage.removeItem(key), setItem: (key, value) => {
      if (key === recent.key && fail) {
        fail = false;
        expect(localStorage.getItem(settingsKey)).toBe(settings("dark").value);
        expect(localStorage.getItem(MIGRATION_RECONNECT_PAUSED)).toBe("true");
        throw new Error("Quota exceeded");
      }
      localStorage.setItem(key, value);
    } };
    await expect(applyMigration(inspectMigration(JSON.stringify(data([settings("dark"), recent]))), target)).rejects.toMatchObject({ issue: "importRestored" });
    expect(localStorage.getItem(settingsKey)).toBe(settings("light").value);
    expect(localStorage.getItem(MIGRATION_RECONNECT_PAUSED)).toBeNull();
  });
  it("rejects prototype keys without installing them", () => {
    const plan = inspectMigration(JSON.stringify(data([settings("dark"), { key: "synchord.terminal.layouts.v1", value: '{"version":1,"sessions":{"__proto__":{"tabs":[]}}}' }])));
    expect(plan.document.entries).toHaveLength(1); expect(plan.skipped).toEqual(["synchord.terminal.layouts.v1"]);
  });
  /**
   * Custom companions were removed on 2026-11-24. An export or backup made
   * before then carries one's atlas, or `null` for none: the rest is imported
   * as ever, the atlas is left out whatever it holds, and the plan says so.
   * Nothing exported or backed up from here on carries one.
   */
  it("imports an older file without its custom companion, says so, and exports none", async () => {
    const atlas = { mimeType: "image/png", dataUrl: "data:image/png;base64,iVBORw0KGgo=", width: 768, height: 1872 };
    for (const customPet of [atlas, { mimeType: "image/png", dataUrl: "data:image/png;base64,AAAA", width: 768, height: 1728 }, "not an atlas"]) {
      const plan = inspectMigration(JSON.stringify({ ...data([settings("dark")]), customPet }));
      expect(plan.document).toEqual(data([settings("dark")]));
      expect([plan.customPetLeftOut, plan.skipped, plan.retired]).toEqual([true, [], []]);
    }
    const none = inspectMigration(JSON.stringify({ ...data([settings("dark")]), customPet: null }));
    expect([none.customPetLeftOut, "customPet" in none.document]).toEqual([false, false]);
    // A custom companion alone is nothing to import.
    expect(() => inspectMigration(JSON.stringify({ ...data([]), customPet: atlas }))).toThrow("empty");

    const target = io();
    const { changed, backup } = await applyMigration(inspectMigration(JSON.stringify({ ...data([settings("dark")]), customPet: atlas })), target);
    expect(changed).toBe(1);
    expect(localStorage.getItem(settingsKey)).toBe(settings("dark").value);
    expect("customPet" in backup).toBe(false);
    const exported = await exportMigration(io(), "source");
    expect(Object.keys(exported.document).sort()).toEqual(["createdAt", "entries", "format", "source", "version"]);
    expect(exported.customPetLeftOut).toBe(false);
  });
  it("can restore an originally empty profile without removing unrelated data", async () => {
    localStorage.setItem("unrelated", "keep");
    const target = io();
    const first = await applyMigration(inspectMigration(JSON.stringify(data([settings("dark")]))), target);
    expect(first.backup.removeKeys).toContain(settingsKey);
    await applyMigration(inspectMigration(JSON.stringify(first.backup)), target);
    expect(localStorage.getItem(settingsKey)).toBeNull();
    expect(localStorage.getItem("unrelated")).toBe("keep");
    expect(() => inspectMigration(JSON.stringify({ ...data([]), removeKeys: ["unrelated"] }))).toThrow("unsupported");
  });
  it("still reads an older export or backup that carries the removed saved terminal tasks, and leaves them out", () => {
    const savedTasks = "synchord.terminal.commandProfiles.v1";
    const valid = { key: savedTasks, value: JSON.stringify({ version: 1, profiles: [{ id: "cmd-1", name: "Clippy", preset: "cargo_clippy" }] }) };
    const plan = inspectMigration(JSON.stringify(data([settings("dark"), valid])));
    expect(plan.document.entries.map((entry) => entry.key)).toEqual([settingsKey]);
    expect(plan.retired).toEqual([savedTasks]);
    expect(plan.skipped).toEqual([]);
    const unknownPreset = { key: savedTasks, value: JSON.stringify({ version: 1, profiles: [{ id: "cmd-1", name: "Deploy", preset: "deploy" }] }) };
    expect(inspectMigration(JSON.stringify(data([settings("dark"), unknownPreset]))).skipped).toEqual([savedTasks]);
    expect(inspectMigration(JSON.stringify({ ...data([settings("dark")]), removeKeys: [savedTasks] })).document.removeKeys).toEqual([savedTasks]);
  });
  describe("only current data travels", () => {
    const connection = { key: "synchord.last-connected-host.v1", value: JSON.stringify({ distro: "Ubuntu", agentdPath: "agentd" }) };
    const savedTasks = { key: "synchord.terminal.commandProfiles.v1", value: JSON.stringify({ version: 1, profiles: [{ id: "cmd-1", name: "Clippy", preset: "cargo_clippy" }] }) };
    const avatar = (agent: string) => ({ agent, mimeType: "image/png", width: 1, height: 1, dataUrl: "data:image/png;base64,AAAA" });
    const avatars = { key: "synchord.desktop.avatars.v1", value: JSON.stringify({ schemaVersion: 1, items: [avatar("copilot"), avatar("codex")] }) };
    const layouts = { key: "synchord.terminal.layouts.v1", value: JSON.stringify({ version: 1, sessions: {
      kept: { tabs: [{ id: "terminal-1", title: "bash", profile: "bash" }, { id: "terminal-2", title: "Clippy", profile: "bash", task: "cargo_clippy" }], activeId: "terminal-2" },
      tasks: { tabs: [{ id: "terminal-1", title: "Test", profile: "bash", task: "cargo_test" }] },
    } }) };
    const record = (document: MigrationDocument, key: string) => JSON.parse(document.entries.find((entry) => entry.key === key)!.value) as Record<string, unknown>;

    it("exports no retired record, and no removed Agent's avatar or retired task tab", async () => {
      for (const item of [settings("dark"), connection, savedTasks, avatars, layouts]) localStorage.setItem(item.key, item.value);
      const { document, retired } = await exportMigration(io(), "source");
      expect(document.entries.map((entry) => entry.key).sort()).toEqual([settingsKey, avatars.key, layouts.key].sort());
      expect(retired).toEqual([]);
      expect(record(document, avatars.key)).toEqual({ schemaVersion: 1, items: [avatar("codex")] });
      expect(record(document, layouts.key)).toEqual({ version: 1, sessions: { kept: { tabs: [{ id: "terminal-1", title: "bash", profile: "bash" }], activeId: "terminal-1" } } });
    });

    it("imports an older export without its retired data, and clears what the profile still holds", async () => {
      localStorage.setItem(savedTasks.key, savedTasks.value);
      const plan = inspectMigration(JSON.stringify(data([settings("dark"), connection, avatars, layouts])));
      expect(plan.retired).toEqual([connection.key]);
      expect(plan.skipped).toEqual([]);
      const target = io();
      await applyMigration(plan, target);
      for (const key of RETIRED_KEYS) expect(localStorage.getItem(key)).toBeNull();
      expect(JSON.parse(localStorage.getItem(avatars.key)!)).toEqual({ schemaVersion: 1, items: [avatar("codex")] });
      expect(Object.keys(JSON.parse(localStorage.getItem(layouts.key)!).sessions)).toEqual(["kept"]);
      // The backup holds only current records, and restores without them too.
      expect(target.saved?.entries.map((entry) => entry.key)).toEqual([]);
      expect(target.saved?.removeKeys).not.toContain(savedTasks.key);
    });

    it("finds nothing to import in a file that carries only retired records", () => {
      expect(() => inspectMigration(JSON.stringify(data([connection])))).toThrow("empty");
      expect(localStorage.getItem(connection.key)).toBeNull();
    });

    it("clears retired records from a profile, and nothing else", () => {
      for (const item of [settings("dark"), connection, savedTasks]) localStorage.setItem(item.key, item.value);
      expect(clearRetiredDesktopData(localStorage)).toBe(2);
      expect(localStorage.getItem(connection.key)).toBeNull();
      expect(localStorage.getItem(savedTasks.key)).toBeNull();
      expect(localStorage.getItem(settingsKey)).toBe(settings("dark").value);
      expect(clearRetiredDesktopData(localStorage)).toBe(0);
    });
  });
  it("does not overwrite the useful backup when the same file is imported twice", async () => {
    const target = io(); const plan = inspectMigration(JSON.stringify(data([settings("dark")])));
    await applyMigration(plan, target);
    await applyMigration(plan, target);
    expect(target.saveBackup).toHaveBeenCalledOnce();
  });
  /**
   * The failure the in-process rollback cannot see.
   *
   * `applyMigration` restores the previous values itself when a write throws,
   * so the only way to end up half-imported is for the process to stop between
   * two writes. Nothing throws, nothing rolls back, and the profile is left as
   * a mixture of two versions. The paused-reconnect flag cannot stand in for a
   * marker, because a successful import sets that too.
   */
  it("marks an import while it is writing and clears the mark when it finishes", async () => {
    localStorage.setItem(settingsKey, settings("light").value);
    await applyMigration(inspectMigration(JSON.stringify(data([settings("dark")]))), io());
    expect(localStorage.getItem(settingsKey)).toBe(settings("dark").value);
    expect(localStorage.getItem(MIGRATION_IN_PROGRESS)).toBeNull();
    expect(interruptedMigration(localStorage)).toBeUndefined();
    // A finished import still pauses reconnection; only the marker distinguishes
    // "finished" from "stopped half way".
    expect(localStorage.getItem(MIGRATION_RECONNECT_PAUSED)).toBe("true");
  });

  /**
   * A process that is killed cannot be simulated from inside itself, so this
   * asserts the property that makes recovery possible: the mark is already set
   * when the first record is written and is still set while the last one is.
   * Stopping anywhere in that window leaves it behind.
   */
  it("holds the mark across every record write, so stopping anywhere leaves it", async () => {
    localStorage.setItem(settingsKey, settings("light").value);
    const target = io();
    const markDuringWrites: (string | null)[] = [];
    const real = localStorage.setItem.bind(localStorage);
    target.storage = {
      getItem: (key) => localStorage.getItem(key),
      removeItem: (key) => localStorage.removeItem(key),
      setItem: (key, value) => {
        if (key !== MIGRATION_IN_PROGRESS && key !== MIGRATION_RECONNECT_PAUSED) {
          markDuringWrites.push(localStorage.getItem(MIGRATION_IN_PROGRESS));
        }
        real(key, value);
      },
    };
    await applyMigration(inspectMigration(JSON.stringify(data([settings("dark"), recent]))), target);
    expect(markDuringWrites).toHaveLength(2);
    expect(markDuringWrites.every((mark) => mark !== null)).toBe(true);
    expect(localStorage.getItem(MIGRATION_IN_PROGRESS)).toBeNull();
  });

  it("keeps the mark when the rollback itself could not finish", async () => {
    localStorage.setItem(settingsKey, settings("light").value);
    const target = io();
    const real = localStorage.setItem.bind(localStorage);
    let writes = 0;
    // Fails on the second record and again during the restore, which is the one
    // case where `applyMigration` cannot put the profile back itself.
    target.storage = {
      getItem: (key) => localStorage.getItem(key),
      removeItem: (key) => localStorage.removeItem(key),
      setItem: (key, value) => { if (++writes > 3) throw new Error("__stopped__"); real(key, value); },
    };
    await expect(applyMigration(inspectMigration(JSON.stringify(data([settings("dark"), recent]))), target))
      .rejects.toMatchObject({ issue: "rollbackIncomplete" });
    const found = interruptedMigration(localStorage);
    expect(found?.source).toBe("Test Tauri profile");
    expect(target.saved?.entries.find((entry) => entry.key === settingsKey)?.value).toBe(settings("light").value);
  });

  it("recovers an interrupted import from the backup, and keeps the backup", async () => {
    localStorage.setItem(settingsKey, settings("light").value);
    localStorage.setItem(recent.key, recent.value);
    const target = io();
    let stored: MigrationDocument | undefined;
    target.saveBackup = vi.fn(async (document: MigrationDocument) => { stored = document; });
    await applyMigration(inspectMigration(JSON.stringify(data([settings("dark")]))), target);

    // Hand-place the state a killed process leaves: new values, mark still set.
    localStorage.setItem(MIGRATION_IN_PROGRESS, JSON.stringify({ startedAt: "2026-09-17T00:00:00Z", source: "Test Tauri profile" }));
    expect(interruptedMigration(localStorage)?.startedAt).toBe("2026-09-17T00:00:00Z");

    // Recovery must not rewrite the backup: one that replaced the good copy
    // with the half-imported state would work once and never again.
    const guarded = io();
    guarded.saveBackup = vi.fn(async () => { throw new Error("the backup must not be rewritten"); });
    guarded.readBackup = vi.fn(async () => stored);
    await recoverInterruptedMigration(guarded);
    expect(guarded.saveBackup).not.toHaveBeenCalled();
    expect(localStorage.getItem(settingsKey)).toBe(settings("light").value);
    expect(localStorage.getItem("synchord.desktop.recent-files.v1")).not.toBeNull();
    expect(interruptedMigration(localStorage)).toBeUndefined();
  });

  it("refuses to recover when no backup was ever saved", async () => {
    localStorage.setItem(MIGRATION_IN_PROGRESS, JSON.stringify({ startedAt: "x", source: "y" }));
    const empty = io(); empty.readBackup = vi.fn(async () => undefined);
    await expect(recoverInterruptedMigration(empty)).rejects.toMatchObject({ issue: "noBackup" });
    expect(interruptedMigration(localStorage)).toBeDefined();
  });

  it("treats an unreadable mark as an interrupted import rather than ignoring it", () => {
    localStorage.setItem(MIGRATION_IN_PROGRESS, "not json");
    expect(interruptedMigration(localStorage)).toEqual({ startedAt: "", source: "" });
    localStorage.removeItem(MIGRATION_IN_PROGRESS);
    expect(interruptedMigration(localStorage)).toBeUndefined();
  });

  it("migrates the legacy theme, with current settings taking precedence", () => {
    const legacy = { key: "synchord.theme", value: "dark" };
    expect(inspectMigration(JSON.stringify(data([legacy]))).document.entries).toEqual([settings("dark")]);
    const plan = inspectMigration(JSON.stringify(data([legacy, settings("light")])));
    expect(plan.document.entries).toEqual([settings("light")]); expect(plan.skipped).toEqual([legacy.key]);
  });
  it("carries the follow-up default and the bookmarks, each read as its own feature reads it", async () => {
    // Both were added after the export was written and had been left out of it.
    const bookmarks = { key: "synchord.desktop.bookmarks.v1", value: JSON.stringify({ schemaVersion: 1, bookmarks: [{ id: "chatgpt", title: "ChatGPT", url: "https://chatgpt.com/" }, { id: "b1", title: "Local app", url: "http://localhost:5173/", mark: "LA" }] }) };
    localStorage.setItem("synchord.desktop.followUp.v1", "steer");
    localStorage.setItem(bookmarks.key, bookmarks.value);
    const exported = await exportMigration(io(), "source");
    expect(exported.document.entries).toEqual(expect.arrayContaining([{ key: "synchord.desktop.followUp.v1", value: "steer" }, bookmarks]));
    localStorage.clear();
    await applyMigration(inspectMigration(JSON.stringify(exported.document)), io());
    expect(readFollowUp()).toBe("steer");
    expect(readBookmarks().map((bookmark) => bookmark.title)).toEqual(["ChatGPT", "Local app"]);
  });
  it("leaves out a follow-up word or a bookmark list its feature would not read", () => {
    const repeated = { id: "b1", title: "One", url: "https://example.com/" };
    const plan = inspectMigration(JSON.stringify(data([settings("dark"),
      { key: "synchord.desktop.followUp.v1", value: "interrupt" },
      { key: "synchord.desktop.bookmarks.v1", value: JSON.stringify({ schemaVersion: 1, bookmarks: [repeated, repeated] }) }])));
    expect(plan.document.entries).toEqual([settings("dark")]);
    expect(plan.skipped).toEqual(["synchord.desktop.followUp.v1", "synchord.desktop.bookmarks.v1"]);
    const script = inspectMigration(JSON.stringify(data([{ key: "synchord.desktop.bookmarks.v1", value: JSON.stringify({ schemaVersion: 1, bookmarks: [{ id: "x", title: "x", url: "javascript:alert(1)" }] }) }, settings("dark")])));
    expect(script.skipped).toEqual(["synchord.desktop.bookmarks.v1"]);
  });
});
