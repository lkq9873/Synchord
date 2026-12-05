import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, describe, expect, it } from "vitest";

import { DEFAULT_IDENTITY, resolveAcceptance, resolveIdentity } from "./previewConfig";

const directories: string[] = [];

afterEach(() => {
  for (const directory of directories.splice(0)) rmSync(directory, { recursive: true, force: true });
});

function resources(contents?: unknown): string {
  const directory = mkdtempSync(join(tmpdir(), "synchord-identity-"));
  directories.push(directory);
  if (contents !== undefined) {
    writeFileSync(join(directory, "synchord-preview.json"), JSON.stringify(contents));
  }
  return directory;
}

/**
 * A preview that shares the installed application's state directory is not a
 * preview: it would seed itself into the settings, layout and pictures the
 * user actually relies on. The identity decides that directory, so it is
 * the one thing here worth testing carefully.
 */
describe("which Synchord this process is", () => {
  it("is the installed identity when nothing says otherwise", () => {
    expect(resolveIdentity(resources(), {})).toEqual(DEFAULT_IDENTITY);
  });

  it("takes a packaged preview identity", () => {
    const directory = resources({ id: "dev.synchord.electron-e2", name: "Synchord E2", titleSuffix: "preview" });
    expect(resolveIdentity(directory, {})).toEqual({
      id: "dev.synchord.electron-e2",
      name: "Synchord E2",
      userDataDir: undefined,
      titleSuffix: "preview",
    });
  });

  it("lets the environment override the packaged one, for a throwaway run", () => {
    const directory = resources({ id: "dev.synchord.electron-e2" });
    const identity = resolveIdentity(directory, {
      SYNCHORD_PREVIEW_ID: "dev.synchord.scratch",
      SYNCHORD_USER_DATA_DIR: "/tmp/synchord-scratch",
    });
    expect(identity.id).toBe("dev.synchord.scratch");
    expect(identity.userDataDir).toBe("/tmp/synchord-scratch");
  });

  /**
   * The id becomes a directory name. A separator or a traversal in it would
   * put the state somewhere the user did not choose -- including, on the wrong
   * value, next to the installed application's own data.
   */
  it("refuses an id that is not a plain directory name", () => {
    for (const id of ["../installed", "a/b", "a\\b", "", " ", "with space"]) {
      expect(resolveIdentity(resources(), { SYNCHORD_PREVIEW_ID: id }).id).toBe(DEFAULT_IDENTITY.id);
    }
  });

  it("ignores an unreadable or nonsensical identity file", () => {
    const directory = resources();
    writeFileSync(join(directory, "synchord-preview.json"), "{ not json");
    expect(resolveIdentity(directory, {})).toEqual(DEFAULT_IDENTITY);
    expect(resolveIdentity(resources([1, 2, 3]), {})).toEqual(DEFAULT_IDENTITY);
  });
});

/**
 * An agent may start a preview of its own to look at the real interface. The installed application must never become one: it
 * would hide itself and open a debugging port on a person's own conversations.
 */
describe("an acceptance run", () => {
  const preview = { id: "dev.synchord.acceptance", name: "Synchord acceptance", userDataDir: "C:\\Temp\\acceptance", titleSuffix: undefined };
  const asked = { SYNCHORD_ACCEPTANCE: "1", SYNCHORD_ACCEPTANCE_PORT: "9333", SYNCHORD_ACCEPTANCE_HOME: "/home/me/acceptance/home" };

  it("is a preview with its own identity and data directory, asked for with a port", () => {
    expect(resolveAcceptance(preview, asked)).toEqual({ port: 9333, home: "/home/me/acceptance/home" });
  });

  it("is never the installed application, nor a preview that shares a default data directory", () => {
    expect(resolveAcceptance(DEFAULT_IDENTITY, asked)).toBeUndefined();
    expect(resolveAcceptance({ ...DEFAULT_IDENTITY, userDataDir: "C:\\Temp\\acceptance" }, asked)).toBeUndefined();
    expect(resolveAcceptance({ ...preview, userDataDir: undefined }, asked)).toBeUndefined();
  });

  it("is not assumed: without the word, a usable port and a home of its own it is an ordinary preview", () => {
    expect(resolveAcceptance(preview, {})).toBeUndefined();
    expect(resolveAcceptance(preview, { SYNCHORD_ACCEPTANCE: "1" })).toBeUndefined();
    expect(resolveAcceptance(preview, { ...asked, SYNCHORD_ACCEPTANCE_PORT: "80" })).toBeUndefined();
    expect(resolveAcceptance(preview, { ...asked, SYNCHORD_ACCEPTANCE: "yes" })).toBeUndefined();
    // Sharing the person's home on the Agent machine is what it exists to avoid.
    expect(resolveAcceptance(preview, { ...asked, SYNCHORD_ACCEPTANCE_HOME: undefined })).toBeUndefined();
    expect(resolveAcceptance(preview, { ...asked, SYNCHORD_ACCEPTANCE_HOME: "relative/home" })).toBeUndefined();
  });

  it("has a Windows home of its own for its Windows service only when one is named on a drive", () => {
    expect(resolveAcceptance(preview, { ...asked, SYNCHORD_ACCEPTANCE_WINDOWS_HOME: "C:\\synchord-build\\run\\home" })).toEqual({ port: 9333, home: "/home/me/acceptance/home", windowsHome: "C:\\synchord-build\\run\\home" });
    for (const named of ["relative\\home", "/home/me", "C:\\run\nC:\\real"]) {
      expect(resolveAcceptance(preview, { ...asked, SYNCHORD_ACCEPTANCE_WINDOWS_HOME: named })?.windowsHome).toBeUndefined();
    }
  });
});
