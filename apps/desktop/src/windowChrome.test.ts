import { beforeEach, describe, expect, it, vi } from "vitest";

const host = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("./desktopHost", () => ({ invokeHost: host.invoke }));

import css from "./styles.css?raw";
import workbenchCss from "./workbench.css?raw";
import { DEFAULT_SKIN } from "./skinPackages";
import { reportWindowChrome } from "./windowChrome";

const root = () => ({ dataset: {} as Record<string, string> }) as unknown as HTMLElement;
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("the window without a strip of its own", () => {
  // Braces: a function handed back from here would be run again as a cleanup.
  beforeEach(() => { host.invoke.mockReset(); });

  it("gives the host the theme's strip and ink for the buttons, and notes that the window has them", async () => {
    host.invoke.mockResolvedValue({ overlay: true });
    const element = root();
    const palette = DEFAULT_SKIN.palettes.light;
    reportWindowChrome(palette, element);
    await settled();
    // The strip's colour (the sidebar's), not the page's.
    expect(host.invoke).toHaveBeenCalledWith("setWindowChrome", { color: palette.sidebar, symbolColor: palette.textPrimary, remember: true });
    expect(element.dataset.windowChrome).toBe("overlay");
  });

  it.each([
    ["a window with a frame of its own", () => Promise.resolve({ overlay: false })],
    ["a host that does not know the command", () => Promise.reject(new Error("unknown command"))],
    ["a host that answers nothing", () => undefined],
    ["a page with no host at all", () => { throw new Error("no host"); }],
  ])("changes nothing for %s", async (_case, answer) => {
    host.invoke.mockImplementation(answer);
    const element = root();
    reportWindowChrome(DEFAULT_SKIN.palettes.dark, element);
    await settled();
    expect(element.dataset.windowChrome).toBe("frame");
  });

  /**
   * The buttons are drawn on a strip of their own across the top (Codex's arrangement), which carries the window, as
   * the header does. A control that took part in the dragging could not be
   * pressed; the sidebar's top, the Synchord name and its button, is laid
   * on the strip.
   */
  it("gives the buttons a strip that carries the window, and keeps the controls pressable", () => {
    const rules = [...css.matchAll(/\n:root\[data-window-chrome="overlay"\] ([^{]+)\{([^}]*)\}/g)].map((match) => [match[1].trim(), match[2].trim()]);
    expect(rules).toEqual([
      [":is(.workbench-header, .rail-top)", "-webkit-app-region: drag;"],
      [':is(.workbench-header, .rail-top) :is(button, a, input, select, textarea, summary, [role="button"], [tabindex])', "-webkit-app-region: no-drag;"],
      // The folder, and what a conversation was started with, say more on hover, which a drag region never does on Windows.
      [".workbench-header :is(.header-project, .header-launch)", "-webkit-app-region: no-drag;"],
      [".workbench-shell", "position: relative; padding-top: env(titlebar-area-height, 32px);"],
      [".workbench-shell::before", 'content: ""; position: absolute; top: 0; right: 0; left: 0; height: env(titlebar-area-height, 32px); background: var(--bg-sidebar); -webkit-app-region: drag;'],
      [".workbench-shell .rail-top", "position: fixed; top: 0; left: 0; z-index: 3; width: var(--left-rail-width); height: env(titlebar-area-height, 32px);"],
      // A dialog drawn over the header's band is pressed, not dragged by.
      [":is(.dialog-backdrop, .git-confirm) > *", "-webkit-app-region: no-drag;"],
    ]);
    // Nothing of it applies to a window that keeps its frame.
    expect(css).not.toMatch(/\n\.workbench-header[^{]*\{[^}]*app-region/);
  });

  /**
   * The buttons lie over the page's top right corner, 138 by 32 px. A dialog
   * no shorter than the window reached under them: at the default window
   * Settings lost 18 by 8 px of its corner.
   */
  it("keeps a dialog below the buttons, and sizes one against the window by the room left", () => {
    const all = [css, workbenchCss].join("\n");
    expect(all).toContain(':root { --dialog-top: 24px; --dialog-clear: 0px; }');
    expect(all).toContain(':root[data-window-chrome="overlay"] { --dialog-top: calc(env(titlebar-area-height, 32px) + 8px); --dialog-clear: calc(var(--dialog-top) - 24px); }');
    expect(all).toMatch(/\n\.dialog-backdrop \{[^}]*padding: var\(--dialog-top\) 24px 24px;/);
    // Every dialog that measures itself by the whole window's height gives
    // up the same room; one that did not would lie under the buttons again.
    const sized = [...all.matchAll(/\n([^{}\n]*(?:-dialog|\.daily-sequential)[^{}\n]*)\{([^}]*)\}/g)]
      .flatMap((rule) => [...rule[2].matchAll(/(?:max-)?height: ([^;]*calc\(100d?vh - [^;]*)/g)].map((declaration) => [rule[1].trim(), declaration[1].trim()]));
    expect(sized.map(([selector]) => selector)).toEqual([
      ".settings-dialog", ".settings-dialog", ".fanout-dialog", ".sequential-dialog", ".user-input-dialog",
      ":root .handoff-dialog, :root .daily-sequential", ":root .user-input-dialog", ":root .approval-dialog",
      ".tool-limits-dialog", ".tool-image-dialog", ".tools-extensions-dialog",
    ]);
    for (const [selector, value] of sized) {
      // This one already leaves the strip's own height above and below it.
      if (selector === ".tools-extensions-dialog") expect(value).toBe("min(680px, calc(100vh - 64px))");
      else expect(value, selector).toMatch(/calc\(100d?vh - \d+px - var\(--dialog-clear\)\)/);
    }
  });
});
