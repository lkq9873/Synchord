import { readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

const MAIN = readFileSync(join(import.meta.dirname, "../main.ts"), "utf8");

function block(source: string, opener: string): string {
  const start = source.indexOf(opener);
  expect(start, `${opener} is not in main.ts`).toBeGreaterThan(-1);
  let depth = 0;
  for (let at = start; at < source.length; at += 1) {
    if (source[at] === "{") depth += 1;
    if (source[at] === "}") {
      depth -= 1;
      if (depth === 0) return source.slice(start, at + 1);
    }
  }
  throw new Error(`${opener} is not closed`);
}

/**
 * Two rules that cost a full afternoon to find, kept as a ratchet because
 * neither fails loudly.
 *
 * Both were measured against a real build, and both produce the same symptom: a
 * Synchord that the user closes, that disappears from the screen, and whose
 * process is still running. Nothing is logged, no exception is raised, and the
 * next launch either starts a second service or is refused by the single-
 * instance lock.
 *
 * A unit test cannot reproduce them without Electron, but reintroducing either
 * is a one-line edit, which is exactly what a guard is for.
 */
describe("the window lifecycle rules the Electron runtime enforces silently", () => {
  it("does not reach for webContents inside the window's own closed handler", () => {
    const handler = block(MAIN, 'window.on("closed"');
    expect(
      handler,
      "`window.webContents` is already gone in `closed`; touching it wedges the process during teardown",
    ).not.toContain("webContents");
    // The id it needs is read while the window is alive.
    expect(MAIN).toContain("const contentsId = window.webContents.id;");
    expect(handler).toContain("surfaces.delete(contentsId)");
  });

  /**
   * A preview and the installed application share Agents, credentials and the
   * session state root, and only one of them should be running. Telling them
   * apart in the taskbar is not cosmetic.
   */
  it("keeps the host's window title instead of adopting the page's", () => {
    const handler = block(MAIN, 'window.webContents.on("page-title-updated"');
    expect(handler).toContain("event.preventDefault();");
    expect(handler).toContain("window.setTitle(windowTitle)");
    expect(MAIN).toMatch(/const windowTitle = identity\.titleSuffix \? `Synchord — \$\{identity\.titleSuffix\}` : "Synchord";/);
  });

  it("re-issues the deferred quit on a later tick, not from inside the quit event", () => {
    const begin = block(MAIN, "function beginQuit()");
    expect(
      begin,
      "quitting again from inside the quit sequence leaves the process running with `quit` already emitted",
    ).toMatch(/setTimeout\(\(\) => app\.quit\(\), 0\)/);
    // One shutdown, however many quit paths arrive.
    expect(begin).toContain("if (quitScheduled) return;");
    const beforeQuit = block(MAIN, 'app.on("before-quit"');
    expect(beforeQuit).toContain("if (serviceStopped) return;");
    expect(beforeQuit).toContain("event.preventDefault();");
  });
});
