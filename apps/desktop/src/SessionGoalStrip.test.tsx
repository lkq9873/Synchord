// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SessionGoalStrip } from "./SessionGoalStrip";
import { callAgentd } from "./rpc";
import type { SessionGoal } from "./generated/SessionGoal";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });
const goal = (status: SessionGoal["status"]): SessionGoal => ({ objective: "Refactor the parser", status, tokensUsed: 42, timeUsedSeconds: 12 });
const buttons = () => within(screen.getByRole("region", { name: "Goal" })).getAllByRole("button").map((button) => button.textContent);

describe("goal strip", () => {
  it("offers what each state allows", () => {
    const { rerender } = render(<SessionGoalStrip connected goal={goal("active")} onError={vi.fn()} running sessionId="s" />);
    expect(screen.getByText("Working on it")).toBeTruthy();
    expect(screen.getByText("42 tokens · 12 s")).toBeTruthy();
    expect(buttons()).toEqual(["Pause", "Clear"]);
    rerender(<SessionGoalStrip connected goal={goal("paused")} onError={vi.fn()} running={false} sessionId="s" />);
    expect(buttons()).toEqual(["Resume", "Clear"]);
    // A spent token budget would only stop it again.
    rerender(<SessionGoalStrip connected goal={goal("budget_limited")} onError={vi.fn()} running={false} sessionId="s" />);
    expect(screen.getByText("Token budget reached")).toBeTruthy();
    expect(buttons()).toEqual(["Clear"]);
    rerender(<SessionGoalStrip connected goal={goal("complete")} onError={vi.fn()} running={false} sessionId="s" />);
    expect(screen.getByText("Complete")).toBeTruthy();
    expect(buttons()).toEqual(["Clear"]);
    rerender(<SessionGoalStrip connected goal={undefined} onError={vi.fn()} running={false} sessionId="s" />);
    expect(screen.queryByRole("region", { name: "Goal" })).toBeNull();
  });

  // Claude Code's goal (2.1.329): set and cleared only, its reason for not being met yet beside it.
  it("offers Clear alone for an Agent that neither pauses nor resumes a goal", () => {
    const { rerender } = render(<SessionGoalStrip connected goal={goal("active")} onError={vi.fn()} pauses={false} running sessionId="s" />);
    expect(buttons()).toEqual(["Clear"]);
    rerender(<SessionGoalStrip connected goal={goal("blocked")} onError={vi.fn()} pauses={false} running={false} sessionId="s" />);
    expect(buttons()).toEqual(["Clear"]);
  });

  it("sends the action to its own conversation and reports a refusal", async () => {
    vi.mocked(callAgentd).mockRejectedValue(new Error("Codex refused the goal change"));
    const onError = vi.fn();
    render(<SessionGoalStrip connected goal={goal("active")} onError={onError} running sessionId="owner" />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Pause" })); });
    expect(callAgentd).toHaveBeenCalledWith("session.setGoal", { sessionId: "owner", action: { type: "pause" } });
    expect(onError).toHaveBeenCalledWith(new Error("Codex refused the goal change"));
  });

  it("shows the progress the Agent reports, clamped for the bar", () => {
    const { rerender } = render(<SessionGoalStrip connected goal={{ objective: "Port the renderer", status: "active", percentComplete: 40, currentWork: "Shaders", nextWork: "Text layout" }} onError={vi.fn()} running sessionId="s" />);
    expect(screen.getByText("40%")).toBeTruthy();
    expect(screen.getByRole("progressbar", { name: "Progress" }).getAttribute("aria-valuenow")).toBe("40");
    expect(screen.getByText("Now:").nextSibling?.textContent).toBe("Shaders");
    expect(screen.getByText("Next:").nextSibling?.textContent).toBe("Text layout");
    // Muse passes estimates over 100 through.
    rerender(<SessionGoalStrip connected goal={{ objective: "Port the renderer", status: "complete", percentComplete: 130 }} onError={vi.fn()} running={false} sessionId="s" />);
    expect(screen.getByText("100%")).toBeTruthy();
    expect(screen.queryByText("Now:")).toBeNull();
    // Codex reports no progress, and shows none.
    rerender(<SessionGoalStrip connected goal={goal("active")} onError={vi.fn()} running sessionId="s" />);
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("disables its controls while disconnected", () => {
    render(<SessionGoalStrip connected={false} goal={goal("paused")} onError={vi.fn()} running={false} sessionId="s" />);
    for (const button of screen.getAllByRole("button")) expect((button as HTMLButtonElement).disabled).toBe(true);
  });

  it("edits the objective in place where the Agent can, and says nothing else changed", async () => {
    vi.mocked(callAgentd).mockResolvedValue({});
    render(<SessionGoalStrip connected editable goal={goal("paused")} onError={vi.fn()} running={false} sessionId="s" />);
    expect(buttons()).toEqual(["Edit", "Resume", "Clear"]);
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const field = screen.getByRole("textbox", { name: "Goal objective" });
    expect((field as HTMLTextAreaElement).value).toBe("Refactor the parser");
    fireEvent.change(field, { target: { value: "Refactor the parser and its tests" } });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Save" })); });
    expect(callAgentd).toHaveBeenCalledWith("session.setGoal", { sessionId: "s", action: { type: "edit", objective: "Refactor the parser and its tests" } });
    expect(screen.queryByRole("textbox")).toBeNull();
    // Unchanged is not sent; Escape leaves it as it was.
    vi.mocked(callAgentd).mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Escape" });
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(callAgentd).not.toHaveBeenCalled();
    cleanup();
    // Grok Build changes no goal in place: nothing to edit.
    render(<SessionGoalStrip connected goal={goal("paused")} onError={vi.fn()} running={false} sessionId="s" />);
    expect(buttons()).toEqual(["Resume", "Clear"]);
  });
});
