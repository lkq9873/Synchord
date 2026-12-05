import { describe, expect, it } from "vitest";

import {
  COMPACT_LAYOUT_BREAKPOINT,
  DEFAULT_WORKBENCH_LAYOUT,
  LEFT_RAIL_MAX_WIDTH,
  LEFT_RAIL_MIN_WIDTH,
  RIGHT_RAIL_MAX_WIDTH,
  RIGHT_RAIL_MIN_WIDTH,
  FILE_TREE_MAX_WIDTH,
  FILE_TREE_MIN_WIDTH,
  clampFileTreeWidth,
  clampRailWidth,
  fitRailWidths,
  MIN_CONVERSATION_WIDTH,
  keyboardRailWidth,
  legacyWorkbenchLayoutView,
  resizeFileTree,
  resizeRailWidth,
  resizeTerminal,
  shouldAutoCollapseRightRail,
} from "./workbenchLayout";

describe("workbench layout", () => {
  it("clamps both rails to their bounded ranges", () => {
    expect(clampRailWidth("left", 1)).toBe(LEFT_RAIL_MIN_WIDTH);
    expect(clampRailWidth("left", 900)).toBe(LEFT_RAIL_MAX_WIDTH);
    expect(clampRailWidth("right", 1)).toBe(RIGHT_RAIL_MIN_WIDTH);
    expect(clampRailWidth("right", 9_000)).toBe(RIGHT_RAIL_MAX_WIDTH);
    expect(clampRailWidth("left", Number.NaN)).toBe(legacyWorkbenchLayoutView(DEFAULT_WORKBENCH_LAYOUT).leftWidth);
  });

  it("resizes outward in the correct direction for each rail", () => {
    expect(resizeRailWidth("left", 248, 20)).toBe(268);
    expect(resizeRailWidth("right", 620, 20)).toBe(600);
    expect(resizeRailWidth("right", 620, -20)).toBe(640);
  });

  it("supports bounded keyboard resizing and ignores unrelated keys", () => {
    expect(keyboardRailWidth("left", 248, "ArrowLeft")).toBe(232);
    expect(keyboardRailWidth("left", 248, "ArrowRight")).toBe(264);
    expect(keyboardRailWidth("right", 620, "ArrowLeft")).toBe(636);
    expect(keyboardRailWidth("right", 620, "ArrowRight")).toBe(604);
    expect(keyboardRailWidth("left", 248, "Home")).toBe(LEFT_RAIL_MIN_WIDTH);
    expect(keyboardRailWidth("right", 248, "End")).toBe(RIGHT_RAIL_MAX_WIDTH);
    expect(keyboardRailWidth("right", 248, "Enter")).toBeUndefined();
  });

  it("auto-collapses only below the compact breakpoint", () => {
    expect(shouldAutoCollapseRightRail(COMPACT_LAYOUT_BREAKPOINT - 1)).toBe(true);
    expect(shouldAutoCollapseRightRail(COMPACT_LAYOUT_BREAKPOINT)).toBe(false);
  });

  it("fits persisted rail widths without collapsing the conversation column", () => {
    expect(fitRailWidths(1_100, 248, 900, true, true)).toEqual({ leftWidth: 230, rightWidth: 300 });
    expect(fitRailWidths(1_440, 420, 960, true, true)).toEqual({ leftWidth: 420, rightWidth: 450 });
    expect(fitRailWidths(1_100, 420, 960, false, true)).toEqual({ leftWidth: 420, rightWidth: 530 });
  });

  it("always leaves the conversation its floor, at every width the rails stay open for", () => {
    /**
     * The floor is set by the composer's action row, which does not wrap on one
     * line under about 446px plus padding. 420 was below that, so the row
     * overflowed and the right rail appeared to cover the message box.
     *
     * Raising it exposed that the three constants have to be satisfiable
     * together: at 1100px, 208 + 360 + 560 + 10 came to 1138 and the fitter
     * could not keep its own promise however hard it shrank. This asserts the
     * property rather than the three numbers, so changing any one of them
     * cannot quietly reintroduce that.
     */
    for (let viewport = COMPACT_LAYOUT_BREAKPOINT; viewport <= 2_400; viewport += 20) {
      for (const [left, right] of [[208, 300], [248, 440], [420, 960], [300, 620]] as const) {
        const fitted = fitRailWidths(viewport, left, right, true, true);
        const conversation = viewport - fitted.leftWidth - fitted.rightWidth - 10;
        expect(conversation, `${viewport}px viewport with rails ${left}/${right}`).toBeGreaterThanOrEqual(MIN_CONVERSATION_WIDTH);
      }
    }
  });

  it("bounds the nested file tree and collapses it past the drag threshold", () => {
    expect(clampFileTreeWidth(1)).toBe(FILE_TREE_MIN_WIDTH);
    expect(clampFileTreeWidth(900)).toBe(FILE_TREE_MAX_WIDTH);
    expect(resizeFileTree(260, 30)).toEqual({ collapsed: false, width: 230 });
    expect(resizeFileTree(230, 70)).toEqual({ collapsed: true, width: 230 });
  });

  it("bounds the bottom terminal and collapses it past the drag threshold", () => {
    expect(resizeTerminal(260, -1_000)).toEqual({ collapsed: false, height: 520 });
    expect(resizeTerminal(260, 40)).toEqual({ collapsed: false, height: 220 });
    expect(resizeTerminal(180, 100)).toEqual({ collapsed: true, height: 180 });
  });
});
