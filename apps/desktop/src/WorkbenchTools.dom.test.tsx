// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useWorkspaceChangeCount } from "./useWorkspaceChangeCount";
import { DockTabs, ToolsToggle, type DockTab } from "./WorkbenchTools";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const TABS: DockTab[] = [
  { view: "files", label: "Files", icon: "files" },
  { view: "changes", label: "Changes", icon: "diff", count: 3 },
  { view: "background", label: "Background", icon: "hourglass", count: 1, attention: "waiting for you" },
  { view: "activity", label: "Activity", icon: "activity" },
];

describe("the panel's tabs", () => {
  it("name each view with what it holds", () => {
    render(<DockTabs active="changes" label="Panel views" onSelect={() => undefined} tabs={TABS} />);
    const tabs = within(screen.getByRole("tablist", { name: "Panel views" })).getAllByRole("tab");
    expect(tabs.map((tab) => tab.getAttribute("aria-label"))).toEqual(["Files", "Changes, 3", "Background, 1, waiting for you", "Activity"]);
    expect(screen.getByRole("tab", { name: "Changes, 3" }).getAttribute("aria-selected")).toBe("true");
    // One tab in the tab order, as the tabs pattern has it.
    expect(tabs.map((tab) => tab.tabIndex)).toEqual([-1, 0, -1, -1]);
  });

  it("move with the arrow keys and wrap at the ends", () => {
    const onSelect = vi.fn();
    render(<DockTabs active="activity" label="Panel views" onSelect={onSelect} tabs={TABS} />);
    fireEvent.keyDown(screen.getByRole("tab", { name: "Activity" }), { key: "ArrowRight" });
    expect(onSelect).toHaveBeenLastCalledWith("files");
    fireEvent.keyDown(screen.getByRole("tab", { name: "Activity" }), { key: "ArrowLeft" });
    expect(onSelect).toHaveBeenLastCalledWith("background");
    fireEvent.keyDown(screen.getByRole("tab", { name: "Activity" }), { key: "Home" });
    expect(onSelect).toHaveBeenLastCalledWith("files");
  });

  describe("in a panel too narrow for the names", () => {
    let frameWidth = 400;
    let fit: (() => void) | undefined;
    beforeEach(() => {
      frameWidth = 400;
      vi.stubGlobal("ResizeObserver", class {
        constructor(callback: () => void) { fit = callback; }
        observe() {}
        disconnect() {}
      });
      vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(function (this: Element) {
        return this.classList.contains("dock-tabs-measure") ? 360 : 0;
      });
      vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(function (this: Element) {
        return this.classList.contains("dock-tabs-frame") ? frameWidth : 0;
      });
    });
    afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

    it("fall back to icons and keep their names, and come back when there is room", () => {
      const { container } = render(<DockTabs active="files" label="Panel views" onSelect={() => undefined} tabs={TABS} />);
      const strip = screen.getByRole("tablist");
      expect(strip.className).not.toContain("compact");
      frameWidth = 300;
      act(() => fit?.());
      expect(strip.className).toContain("compact");
      expect(container.querySelectorAll('[role="tab"] .dock-tab-label')).toHaveLength(0);
      expect(container.querySelectorAll('[role="tab"] svg')).toHaveLength(4);
      expect(screen.getByRole("tab", { name: "Changes, 3" }).getAttribute("title")).toBe("Changes");
      frameWidth = 420;
      act(() => fit?.());
      expect(strip.className).not.toContain("compact");
    });
  });
});

describe("the header's panel control", () => {
  it("carries a closed panel's counts, each opening its view", () => {
    const onOpen = vi.fn();
    const onToggle = vi.fn();
    const { rerender } = render(<ToolsToggle hideLabel="Hide panel" label="Panel" onOpen={onOpen} onToggle={onToggle} open={false} showLabel="Show panel" tabs={TABS} />);
    fireEvent.click(screen.getByRole("button", { name: "Show panel" }));
    expect(onToggle).toHaveBeenCalled();
    expect(screen.getAllByRole("button").map((button) => button.getAttribute("aria-label"))).toEqual(["Show panel", "Changes, 3", "Background, 1, waiting for you"]);
    fireEvent.click(screen.getByRole("button", { name: "Background, 1, waiting for you" }));
    expect(onOpen).toHaveBeenCalledWith("background");
    rerender(<ToolsToggle hideLabel="Hide panel" label="Panel" onOpen={onOpen} onToggle={onToggle} open showLabel="Show panel" tabs={TABS} />);
    expect(screen.getAllByRole("button").map((button) => button.getAttribute("aria-label"))).toEqual(["Hide panel"]);
  });
});

describe("the change count", () => {
  const status = (count: number, repository = true) => ({ repository, revision: `r${count}`, changes: Array.from({ length: count }, (_, at) => ({ path: `f${at}`, kind: "modified", staged: false, unstaged: true, status: " M" })) });

  it("is read when a conversation opens and again after each finished turn", async () => {
    vi.mocked(callAgentd).mockResolvedValue(status(2));
    const { result, rerender } = renderHook(({ key }) => useWorkspaceChangeCount("s", key, true), { initialProps: { key: 0 } });
    await waitFor(() => expect(result.current.count).toBe(2));
    vi.mocked(callAgentd).mockResolvedValue(status(5));
    rerender({ key: 1 });
    await waitFor(() => expect(result.current.count).toBe(5));
    expect(callAgentd).toHaveBeenCalledWith("git.status", { sessionId: "s" });
  });

  it("takes the Changes view's reads, and is no count outside a repository", async () => {
    vi.mocked(callAgentd).mockResolvedValue(status(0, false));
    const { result } = renderHook(() => useWorkspaceChangeCount("s", 0, true));
    await waitFor(() => expect(callAgentd).toHaveBeenCalled());
    expect(result.current.count).toBeUndefined();
    act(() => result.current.report("s", status(4) as never));
    expect(result.current.count).toBe(4);
  });

  it("keeps the last count when a read fails, and reads nothing while disconnected", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce(status(3)).mockRejectedValue(new Error("offline"));
    const { result, rerender } = renderHook(({ key, connected }) => useWorkspaceChangeCount("s", key, connected), { initialProps: { key: 0, connected: true } });
    await waitFor(() => expect(result.current.count).toBe(3));
    rerender({ key: 1, connected: true });
    await waitFor(() => expect(callAgentd).toHaveBeenCalledTimes(2));
    expect(result.current.count).toBe(3);
    rerender({ key: 2, connected: false });
    expect(callAgentd).toHaveBeenCalledTimes(2);
  });
});
