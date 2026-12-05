// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { BackgroundMark, BackgroundPanel } from "./BackgroundPanel";

afterEach(() => { cleanup(); vi.clearAllMocks(); });

const quiet = { running: 0, failed: [], waiting: [], any: false };

describe("background mark", () => {
  it("shows what runs and opens the view", () => {
    const onToggle = vi.fn();
    render(<BackgroundMark onToggle={onToggle} open={false} summary={{ ...quiet, running: 2, any: true }} />);
    const mark = screen.getByRole("button", { name: "Background: 2 running in the background" });
    expect(mark.textContent).toBe("2");
    expect(mark.className).toContain("is-running");
    fireEvent.click(mark);
    expect(onToggle).toHaveBeenCalled();
  });

  it("warns when a member waits for the user, before a failure", () => {
    render(<BackgroundMark onToggle={vi.fn()} open={false} summary={{ ...quiet, running: 1, waiting: ["m"], failed: ["task:t"], any: true }} />);
    const mark = screen.getByRole("button", { name: "Background: 1 running in the background · 1 waiting for you · 1 failed" });
    expect(mark.className).toContain("is-waiting");
  });

  it("stays, quiet, once everything finished, and is absent when there never was anything", () => {
    render(<BackgroundMark onToggle={vi.fn()} open={false} summary={{ ...quiet, any: true }} />);
    const mark = screen.getByRole("button", { name: "Background: nothing running; open to see what ran" });
    expect(mark.className).toContain("is-quiet");
    expect(mark.textContent).toBe("");
    cleanup();
    render(<BackgroundMark onToggle={vi.fn()} open={false} summary={quiet} />);
    expect(screen.queryByRole("button")).toBeNull();
  });
});

describe("background view", () => {
  const handlers = { agentName: () => "Codex", loadMember: vi.fn(async () => ({})), onOpenMember: vi.fn(), onStopMembers: vi.fn(async () => undefined) };
  it("says so when nothing runs in the background", () => {
    render(<BackgroundPanel {...handlers} sessionId="s" tasks={undefined} tasksConnected team={undefined} teamConnected waiting={new Set()} />);
    expect(screen.getByText("Nothing runs in the background of this conversation.")).toBeTruthy();
  });

  it("names a member's leader and opens it", () => {
    const onOpen = vi.fn();
    render(<BackgroundPanel {...handlers} memberOf={{ title: "Refactor", onOpen }} sessionId="s" tasks={undefined} tasksConnected team={undefined} teamConnected waiting={new Set()} />);
    expect(screen.getByText("Member of Refactor")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open leader" }));
    expect(onOpen).toHaveBeenCalled();
  });

  it("lists the conversation's background tasks", () => {
    render(<BackgroundPanel {...handlers} sessionId="s" tasks={{ observing: true, items: [{ id: "t", description: "Build", ambient: false, status: "running" }], liveBackground: [{ id: "t", description: "Build", ambient: false }] }} tasksConnected team={undefined} teamConnected waiting={new Set()} />);
    expect(screen.getByRole("region", { name: "Tasks" })).toBeTruthy();
    expect(screen.getByText("Build")).toBeTruthy();
    expect(screen.queryByText(/Nothing runs/)).toBeNull();
  });

  // What finished is cleared from the view (after Claude's desktop).
  it("clears what finished through the conversation's shelf, and says nothing runs once it is gone", () => {
    const tasks = { observing: true, liveBackground: [], items: [{ id: "t", description: "Build", ambient: false, kind: "local_bash", status: "completed", exitCode: 0 }] };
    const clear = vi.fn();
    const { rerender } = render(<BackgroundPanel {...handlers} sessionId="s" shelf={{ raised: new Set(), cleared: new Set(), clear }} tasks={tasks} tasksConnected team={undefined} teamConnected waiting={new Set()} />);
    expect(screen.getByRole("button", { name: /^Completed 1/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Clear completed tasks" }));
    expect(clear).toHaveBeenCalledWith(["task:t"]);
    rerender(<BackgroundPanel {...handlers} sessionId="s" shelf={{ raised: new Set(), cleared: new Set(["task:t"]), clear }} tasks={tasks} tasksConnected team={undefined} teamConnected waiting={new Set()} />);
    expect(screen.queryByRole("region", { name: "Tasks" })).toBeNull();
    expect(screen.getByText("Nothing runs in the background of this conversation.")).toBeTruthy();
  });
});
