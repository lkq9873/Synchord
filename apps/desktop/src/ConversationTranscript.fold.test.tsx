// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { ConversationTranscript, answerStart } from "./ConversationTranscript";
import type { RenderedTurn, TurnSegment } from "./sessionHydration";

afterEach(cleanup);

/**
 * Once a turn has ended on its answer, its work before the answer folds under
 * its duration line, which opens it again. The answer, what it changed and the person's words
 * sent into it stay; a turn at work, failed or stopped stays open.
 */
const tool = (id: string, title: string): TurnSegment => ({ type: "tool", key: `tool:${id}`, tool: { id, title, status: "completed", kind: "execute", detail: { type: "command", command: title } } } as TurnSegment);
const said = (id: string, text: string): TurnSegment => ({ type: "text", key: `text:${id}`, text });
const turn = (partial: Partial<RenderedTurn>): RenderedTurn => ({
  turnId: "t1", prompt: "fix the test", attachments: [], steeredPrompts: [], segments: [], assistantText: "", thoughtText: "", commandOutput: false, producedNothing: false,
  terminalStatus: "completed", timing: { startedAtUnixMs: 0, elapsedMs: 192_000 }, ...partial,
});
const work: TurnSegment[] = [{ type: "thought", key: "thought:1", text: "Read the test first." }, tool("a", "cargo test -p parser"), said("1", "One assertion is stale."), tool("b", "cargo test")];
const answer = said("2", "Fixed: the parser keeps the last token.");

function show(turns: RenderedTurn[], activeTurnId?: string, unfolded = false) {
  return render(<ConversationTranscript activeTurnId={activeTurnId} agentName="Codex" avatar={<span />} onCheckHealth={() => undefined} onCopy={() => undefined}
    onOpenReference={() => undefined} turns={turns} unfolded={unfolded} workspacePath="/w" />);
}

describe("a finished turn's work, folded before its answer", () => {
  it("folds under the duration line, which opens and closes it", () => {
    const { container } = show([turn({ segments: [...work, answer], assistantText: "One assertion is stale.Fixed: the parser keeps the last token.", diff: { text: "diff --git a/p.rs b/p.rs\n--- a/p.rs\n+++ b/p.rs\n@@ -1 +1 @@\n-a\n+b\n" } })]);
    const line = screen.getByRole("button", { name: /Worked for 3m 12s/ });
    expect(line.getAttribute("aria-expanded")).toBe("false");
    expect(container.textContent).toContain("Fixed: the parser keeps the last token.");
    expect(container.textContent).not.toContain("One assertion is stale.");
    expect(container.textContent).not.toContain("cargo test -p parser");
    // What the turn changed stays in view.
    expect(container.querySelector(".turn-changes")).toBeTruthy();
    fireEvent.click(line);
    expect(line.getAttribute("aria-expanded")).toBe("true");
    expect(container.textContent).toContain("One assertion is stale.");
    expect(container.textContent).toContain("Fixed: the parser keeps the last token.");
    fireEvent.click(line);
    expect(container.textContent).not.toContain("One assertion is stale.");
  });

  it("keeps the person's words sent into the turn, the line leading the turn", () => {
    const { container } = show([turn({ steeredPrompts: ["and the other file"], segments: [...work, { type: "steered", key: "steered:s", prompt: "and the other file" }, tool("c", "cargo build"), answer] })]);
    const text = () => container.textContent ?? "";
    expect(text()).toContain("and the other file");
    expect(text()).not.toContain("One assertion is stale.");
    expect(text()).not.toContain("cargo build");
    expect(text().indexOf("Worked for")).toBeLessThan(text().indexOf("and the other file"));
    expect(text().indexOf("and the other file")).toBeLessThan(text().indexOf("Fixed: the parser"));
    fireEvent.click(screen.getByRole("button", { name: /Worked for/ }));
    expect(text()).toContain("One assertion is stale.");
    expect(text()).toContain("cargo build");
    // Opened, the line heads the work it opened, once.
    expect(text().indexOf("Worked for")).toBeLessThan(text().indexOf("One assertion is stale."));
    expect(screen.getAllByRole("button", { name: /Worked for/ })).toHaveLength(1);
  });

  it("stays open while the turn works, when it failed or was stopped, and where it ended on no words", () => {
    const text = (view: ReturnType<typeof show>) => view.container.textContent ?? "";
    const running = show([turn({ terminalStatus: undefined, timing: { startedAtUnixMs: Date.now() }, segments: [...work, answer] })], "t1");
    expect(text(running)).toContain("One assertion is stale.");
    expect(screen.queryByRole("button", { name: /Worked for/ })).toBeNull();
    cleanup();
    for (const terminalStatus of ["failed", "cancelled"] as const) {
      const ended = show([turn({ terminalStatus, segments: [...work, answer] })]);
      expect(text(ended)).toContain("One assertion is stale.");
      cleanup();
    }
    const noWords = show([turn({ segments: work })]);
    expect(text(noWords)).toContain("cargo test");
    expect(screen.queryByRole("button", { name: /Worked for/ })).toBeNull();
  });

  it("opens every turn while finding, and says its steps where no time was kept", () => {
    const finding = show([turn({ segments: [...work, answer] })], undefined, true);
    expect(finding.container.textContent).toContain("One assertion is stale.");
    cleanup();
    show([turn({ timing: undefined, segments: [...work, answer] })]);
    expect(screen.getByRole("button", { name: "Steps" })).toBeTruthy();
  });

  it("finds where an answer begins: its words after the last step, notices among them", () => {
    expect(answerStart([...work, answer])).toBe(4);
    expect(answerStart([...work, answer, { type: "notice", key: "n", level: "info", text: "Context compacted." }])).toBe(4);
    expect(answerStart(work)).toBe(-1);
    expect(answerStart([answer])).toBe(0);
    // A document written for review is part of the answer: the plan and its Proceed stay in sight.
    const plan = { type: "tool", key: "tool:plan", tool: { id: "plan", title: "Create implementation plan", status: "completed", kind: "edit",
      detail: { type: "artifact", name: "plan.md", path: "/brain/plan.md", content: { text: "## Goal" }, review: true } } } as (typeof work)[number];
    expect(answerStart([...work, plan, answer])).toBe(4);
    // One that asks for nothing is the work's.
    const walkthrough = { ...plan, key: "tool:walk", tool: { ...(plan as { tool: object }).tool, detail: { type: "artifact", name: "walkthrough.md", path: "/brain/walkthrough.md" } } } as (typeof work)[number];
    expect(answerStart([...work, walkthrough, answer])).toBe(5);
  });
});
