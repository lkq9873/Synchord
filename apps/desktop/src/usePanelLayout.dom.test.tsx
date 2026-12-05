// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { DEFAULT_WORKBENCH_LAYOUT } from "./workbenchLayout";
import { usePanelLayout } from "./usePanelLayout";

describe("usePanelLayout", () => {
  it("owns panel geometry in one collection and treats file focus as a preset", () => {
    const { result } = renderHook(() => usePanelLayout(DEFAULT_WORKBENCH_LAYOUT));

    act(() => {
      result.current.setLeftRailWidth(312);
      result.current.setRightRailCollapsed(true);
      result.current.setTerminalHeight((height) => height + 20);
      result.current.setFileFocusMode(true);
    });

    expect(result.current.layout.panels).toHaveLength(5);
    expect(result.current.layout.panels.find((panel) => panel.id === "navigation")?.size).toBe(312);
    expect(result.current.layout.panels.find((panel) => panel.id === "inspector")?.collapsed).toBe(true);
    expect(result.current.terminalHeight).toBe(280);
    expect(result.current.layout.preset).toBe("file_focus");
    expect(result.current.fileFocusMode).toBe(true);
  });
});
