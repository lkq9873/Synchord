// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const host = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("./desktopHost", () => ({ invokeHost: host.invoke }));

import { DEFAULT_SKIN } from "./skinPackages";
import { followDialogs, reportWindowChrome, underVeils } from "./windowChrome";

const BACKDROP = "rgba(3, 5, 8, 0.72)";
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
const sentColors = () => host.invoke.mock.calls.filter(([command]) => command === "setWindowChrome").map(([, colors]) => colors);

describe("the window's buttons under a dialog's veil", () => {
  let stop: () => void = () => undefined;
  beforeEach(() => {
    host.invoke.mockReset();
    host.invoke.mockResolvedValue({ overlay: true });
  });
  afterEach(() => {
    stop();
    document.body.replaceChildren();
  });

  it("lays the veil's colour over a colour at the veil's opacity", () => {
    // 0.72 of the veil and 0.28 of white, channel by channel.
    expect(underVeils("#ffffff", [BACKDROP])).toBe("#4a4b4d");
    expect(underVeils("#000000", [BACKDROP])).toBe("#020406");
    // Two dialogs, one over the other, are two veils.
    const twice = underVeils("#ffffff", [BACKDROP, BACKDROP]);
    expect(parseInt(twice.slice(1, 3), 16)).toBeLessThan(0x4a);
    // Nothing open, nothing changed; a veil whose colour is unreadable is the backdrop's.
    expect(underVeils("#fbfbfb", [])).toBe("#fbfbfb");
    expect(underVeils("#ffffff", [""])).toBe(underVeils("#ffffff", [BACKDROP]));
    expect(underVeils("#ffffff", ["rgba(0, 0, 0, 0.46)"])).toBe("#8a8a8a");
  });

  /**
   * A dialog dimmed the page and Windows'
   * three buttons stayed bright beside it. They take the veiled colours while
   * one is open and their own back when it closes; a page streaming in
   * changes nothing of them.
   */
  it("dims the buttons while a dialog is open and gives their colours back when it closes", async () => {
    const palette = DEFAULT_SKIN.palettes.light;
    reportWindowChrome(palette);
    stop = followDialogs();
    expect(sentColors()).toEqual([{ color: palette.sidebar, symbolColor: palette.textPrimary, remember: true }]);

    const dialog = document.createElement("div");
    dialog.className = "dialog-backdrop";
    dialog.style.backgroundColor = BACKDROP;
    dialog.append(document.createElement("section"));
    document.body.append(dialog);
    await settled();
    expect(sentColors().at(-1)).toEqual({ color: underVeils(palette.sidebar, [BACKDROP]), symbolColor: underVeils(palette.textPrimary, [BACKDROP]), remember: false });
    expect(document.documentElement.dataset.windowChrome).toBe("overlay");

    const calls = sentColors().length;
    const line = document.createElement("p");
    line.textContent = "streamed";
    document.body.append(line);
    dialog.firstElementChild!.append(document.createElement("span"));
    await settled();
    expect(sentColors()).toHaveLength(calls);

    dialog.remove();
    await settled();
    expect(sentColors().at(-1)).toEqual({ color: palette.sidebar, symbolColor: palette.textPrimary, remember: true });
  });

  it("keeps a theme chosen with a dialog open under the veil", async () => {
    stop = followDialogs();
    const dialog = document.createElement("div");
    dialog.className = "dialog-backdrop";
    dialog.style.backgroundColor = BACKDROP;
    document.body.append(dialog);
    const dark = DEFAULT_SKIN.palettes.dark;
    reportWindowChrome(dark);
    await settled();
    expect(sentColors().at(-1)).toEqual({ color: underVeils(dark.sidebar, [BACKDROP]), symbolColor: underVeils(dark.textPrimary, [BACKDROP]), remember: false });
  });
});
