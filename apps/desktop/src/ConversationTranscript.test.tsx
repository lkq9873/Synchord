import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ConversationTranscript } from "./ConversationTranscript";
import type { RenderedTurn } from "./sessionHydration";

function turn(partial: Partial<RenderedTurn> & Pick<RenderedTurn, "turnId">): RenderedTurn {
  return {
    prompt: "fix the test",
    attachments: [],
    steeredPrompts: [],
    segments: [],
    assistantText: "",
    thoughtText: "",
    commandOutput: false,
    producedNothing: false,
    ...partial,
  };
}

function render(turns: RenderedTurn[], activeTurnId?: string, unfolded = false) {
  return renderToStaticMarkup(
    <ConversationTranscript
      activeTurnId={activeTurnId}
      unfolded={unfolded}
      agentName="Codex"
      avatar={<span className="test-avatar" />}
      onCheckHealth={() => undefined}
      onCopy={() => undefined}
      onOpenReference={() => undefined}
      turns={turns}
      workspacePath="/w"
    />,
  );
}

describe("ConversationTranscript", () => {
  it("offers Claude Code's usage report under a finished /insights reply alone", () => {
    const insights = (turns: RenderedTurn[], activeTurnId?: string, opener = true) => renderToStaticMarkup(
      <ConversationTranscript activeTurnId={activeTurnId} agentName="Claude Code" avatar={<span />} onCheckHealth={() => undefined}
        onCopy={() => undefined} onOpenInsights={opener ? () => undefined : undefined} onOpenReference={() => undefined} turns={turns} workspacePath="/w" />,
    );
    const button = "Open usage report";
    const report = turn({ turnId: "report", prompt: "/insights", terminalStatus: "completed", assistantText: "Your report is at file:///home/u/.claude/usage-data/report.html" });
    expect(insights([report])).toContain(button);
    expect(insights([{ ...report, prompt: "  /insights last week" }])).toContain(button);
    expect(insights([{ ...report, turnId: "running", terminalStatus: undefined }], "running")).not.toContain(button);
    expect(insights([{ ...report, terminalStatus: "failed" }])).not.toContain(button);
    expect(insights([{ ...report, prompt: "/insightsful" }])).not.toContain(button);
    expect(insights([{ ...report, prompt: "what are /insights?" }])).not.toContain(button);
    // Another Agent's conversation is given no opener.
    expect(insights([report], undefined, false)).not.toContain(button);
  });

  it("offers Rewind on a finished message of the user's, not on a running one or a command Synchord answered", () => {
    const rewindable = (turns: RenderedTurn[], activeTurnId?: string, agent = "claude") => renderToStaticMarkup(
      <ConversationTranscript activeTurnId={activeTurnId} agent={agent} agentName="Claude Code" avatar={<span />} onCheckHealth={() => undefined}
        onCopy={() => undefined} onOpenReference={() => undefined} onRewind={() => undefined} turns={turns} workspacePath="/w" />,
    );
    const label = 'aria-label="Rewind to before this message"';
    expect(rewindable([turn({ turnId: "done", terminalStatus: "completed" })])).toContain(label);
    expect(rewindable([turn({ turnId: "running" })], "running")).not.toContain(label);
    expect(rewindable([turn({ turnId: "hooks", prompt: "/hooks", commandOutput: true, terminalStatus: "completed" })])).not.toContain(label);
    // A `!` command Synchord ran is held by no Agent; Codex's own is, and Muse
    // Code's is beside its messages, none of which it goes back to.
    expect(rewindable([turn({ turnId: "shell", prompt: "! ls", synchordShell: true, terminalStatus: "completed" })])).not.toContain(label);
    expect(rewindable([turn({ turnId: "shell", prompt: "! ls", terminalStatus: "completed" })], undefined, "codex")).toContain(label);
    expect(rewindable([turn({ turnId: "shell", prompt: "! ls", terminalStatus: "completed" })], undefined, "muse")).not.toContain(label);
    expect(rewindable([turn({ turnId: "done", prompt: "a message", terminalStatus: "completed" })], undefined, "muse")).toContain(label);
    // Without an Agent that keeps checkpoints, none.
    expect(render([turn({ turnId: "done", terminalStatus: "completed" })])).not.toContain(label);
  });

  it("shows a turn the Agent began itself as a note, not as the user's message", () => {
    const html = render([turn({ turnId: "reply", prompt: "", origin: { type: "background_task", summary: "Background command completed (exit code 0)" }, terminalStatus: "completed", segments: [{ type: "text", key: "a", text: "The command finished." }], assistantText: "The command finished." })]);
    expect(html).toContain("Continued on its own after a background task finished");
    expect(html).toContain("Background command completed (exit code 0)");
    expect(html).not.toContain("user-message");
    expect(html).toContain("The command finished.");
  });

  it("shows a step toward a goal, or a turn begun for no stated reason, as a note", () => {
    const html = render([
      turn({ turnId: "step", prompt: "", origin: { type: "goal", objective: "Refactor the parser" }, terminalStatus: "completed" }),
      turn({ turnId: "own", prompt: "", origin: { type: "agent" }, terminalStatus: "completed" }),
    ]);
    expect(html).toContain("Continued toward the goal on its own");
    expect(html).toContain("Refactor the parser");
    expect(html).toContain("Began this turn on its own");
    expect(html).not.toContain("user-message");
  });

  it("shows the heads' reports Synchord handed a lead as a digest, not as the user's message", () => {
    const prompt = "Reports from your heads, sent by Synchord:\n\n## h1 · Codex · Parser — completed\n\nMerged into your checkout: src/parser.rs.\n\nFixed the parser.\n\nBuild on these reports rather than redoing them. Then answer the user.\n";
    const html = render([turn({ turnId: "reports", prompt, origin: { type: "team", heads: ["h1", "h2"] }, terminalStatus: "completed" })]);
    expect(html).toContain("Synchord handed over reports from 2 members");
    expect(html).toContain("Parser");
    expect(html).toContain("h1 · Codex · Done");
    expect(html).toContain("Merged into your checkout: src/parser.rs.");
    expect(html).toContain("Fixed the parser.");
    // The lead's own instructions are not the heads' report.
    expect(html).not.toContain("Build on these reports");
    expect(html).not.toContain("user-message");
  });

  it("marks the team note Synchord added instead of setting it under the user's words", () => {
    const html = render([turn({ turnId: "t", prompt: "Split the refactor.\n\n---\nSynchord team: you may hand self-contained parts of this job", terminalStatus: "completed" })]);
    expect(html).toContain("<p>Split the refactor.</p>");
    // A mark beside the message, the note on hover; no line of its own.
    expect(html).toMatch(/class="message-team-mark"[^>]*title="Team note added by Synchord\n\nSynchord team: you may hand/);
    expect(html).not.toContain("<details");
  });

  it("shows a review request's brief as the user's words and folds the evidence Synchord sent", () => {
    const prompt = "Check two().\n\n---\nSynchord review request · round 1\n\nYou are reviewing work from Codex's conversation";
    const html = render([turn({ turnId: "r", prompt, terminalStatus: "completed" })]);
    expect(html).toContain("<p>Check two().</p>");
    expect(html).toContain('class="review-request-evidence"');
    expect(html).toContain("The evidence Synchord sent with this brief");
    expect(html).toMatch(/<pre>---\nSynchord review request · round 1/);
    expect(html).not.toContain("<p>Check two().\n");
  });

  it("shows returned review findings as Synchord's turn, the message folded", () => {
    const prompt = "Synchord review findings · round 2\n\nClaude Code reviewed your work…\n\nThe findings:\n> src/lib.rs:2 is wrong.";
    const html = render([turn({ turnId: "back", prompt, origin: { type: "review", review_id: "r1", round: 2, reviewer: "claude" }, terminalStatus: "completed" })]);
    expect(html).toContain("Synchord returned Claude Code&#x27;s review, round 2");
    expect(html).toContain("The message Synchord sent");
    expect(html).toContain("src/lib.rs:2 is wrong.");
    expect(html).not.toContain("user-message");
  });

  it("says a turn the service's stopping ended is interrupted, not stopped by the person", () => {
    const html = render([turn({ turnId: "cut", terminalStatus: "cancelled", interrupted: true }), turn({ turnId: "stopped", terminalStatus: "cancelled" })]);
    expect(html).toContain("Interrupted");
    expect(html).toContain("Synchord&#x27;s service stopped during this turn; it was not finished.");
    expect(html.match(/>Cancelled</g)).toHaveLength(1);
  });

  // A running /compact must not read as words sent for an answer: it was stopped as one.
  it("says a compaction is one while it runs and when it ends, never as a turn that produced nothing", () => {
    const running = render([turn({ turnId: "c", prompt: "/compact" })], "c");
    expect(running).toContain("Compacting the context");
    const html = render([
      turn({ turnId: "done", prompt: "/compact", terminalStatus: "completed", producedNothing: true }),
      turn({ turnId: "stopped", prompt: "/compact", terminalStatus: "cancelled" }),
      turn({ turnId: "codex", prompt: "/compact", terminalStatus: "completed", segments: [{ type: "notice", key: "n", level: "info", text: "Context compacted" }] }),
    ]);
    expect(html.match(/Context compacted\./g)).toHaveLength(1);
    expect(html).toContain("The compaction did not finish; the context is as it was.");
    expect(html).not.toContain("without producing anything");
    expect(html).not.toContain("No text output");
  });

  it("keeps recorded changes after a cancelled turn and does not invent them for old history", () => {
    const html = render([turn({ turnId: "stopped", terminalStatus: "cancelled", diff: { text: "diff --git a/test.ts b/test.ts\n--- a/test.ts\n+++ b/test.ts\n@@ -1 +1 @@\n-old\n+new\n" } }), turn({ turnId: "old", terminalStatus: "completed" })]);
    expect(html.match(/aria-label="Changes this turn"/g)).toHaveLength(1);
    // One folded line until it is opened: how much
    // changed, not yet which files.
    expect(html).toContain("1 file");
    expect(html).toContain('aria-expanded="false"');
    expect(html).not.toContain("test.ts");
  });

  // The summary grew through the turn, in the way of
  // the work; it belongs at the end.
  it("shows what a turn changed once it has ended, not while it works", () => {
    const diff = { text: "diff --git a/test.ts b/test.ts\n--- a/test.ts\n+++ b/test.ts\n@@ -1 +1 @@\n-old\n+new\n" };
    const working = render([turn({ turnId: "now", diff })], "now");
    expect(working).not.toContain('aria-label="Changes this turn"');
    const ended = render([turn({ turnId: "now", terminalStatus: "completed", diff })]);
    expect(ended.match(/aria-label="Changes this turn"/g)).toHaveLength(1);
  });

  it("draws the prompt, what was steered in where it landed, and the Agent's timeline around it", () => {
    // Opened: a finished turn's work folds (ConversationTranscript.fold.test.tsx).
    const html = render([turn({
      turnId: "t1",
      steeredPrompts: ["use the other file"],
      segments: [
        { type: "text", key: "text:1", text: "Looking at the first file." },
        { type: "steered", key: "steered:2", prompt: "use the other file" },
        { type: "tool", key: "tool:c1", tool: { id: "c1", title: "cargo test", status: "completed", kind: "execute", detail: { type: "command", command: "cargo test" } } },
        { type: "text", key: "text:3", text: "All green." },
      ],
      assistantText: "Looking at the first file.All green.",
      terminalStatus: "completed",
    })], undefined, true);
    expect(html).toContain("fix the test");
    expect(html).toContain("cargo test");
    expect(html).toContain("test-avatar");
    expect(html).toContain("Codex");
    // The person's words sit between what the Agent had done and what it
    // did next, once, as a message of theirs.
    const at = (text: string) => html.indexOf(text);
    expect(at("fix the test")).toBeLessThan(at("Looking at the first file."));
    expect(at("Looking at the first file.")).toBeLessThan(at("use the other file"));
    expect(at("use the other file")).toBeLessThan(at("All green."));
    expect(html.match(/use the other file/g)).toHaveLength(1);
    expect(html.match(/steered-message/g)).toHaveLength(1);
    // The turn's state and its actions are on its last part only.
    expect(html.match(/turn-state/g)?.length ?? 0).toBeLessThanOrEqual(2);
    expect(html.match(/agent-message-part/g)).toHaveLength(1);
  });

  // The command or skill a message was sent with leads its words, in bold,
  // as typed, not as a badge above the bubble.
  it("leads a sent message's words with its command in bold, inside the bubble", () => {
    const review = { reference: { sessionId: "s", id: "native:review" }, name: "review", kind: "command_or_skill" as const };
    const html = render([turn({
      turnId: "t1",
      prompt: "the parser",
      skill: review,
      steeredPrompts: [""],
      segments: [{ type: "steered", key: "steered:2", prompt: "", skill: { ...review, name: "compact" } }, { type: "text", key: "text:3", text: "Done." }],
      assistantText: "Done.",
      terminalStatus: "completed",
    })]);
    // The hover still says what was asked for.
    expect(html).toContain('<p><strong class="message-skill" title="Requested by you. Execution results appear in the Agent reply.">/review</strong> the parser</p>');
    // A command sent alone is a message like any other.
    expect(html).toContain('>/compact</strong></p>');
    expect(html).not.toContain("skill-badge");
  });

  // Only the latest turn, once it has ended, can be replied to from a row.
  it("hands the reply to the latest ended turn only", () => {
    const plan = { type: "tool" as const, key: "tool:p", tool: { id: "p", title: "Plan", status: "completed" as const, kind: "edit" as const,
      detail: { type: "artifact" as const, name: "plan.md", path: "/brain/plan.md", content: { text: "Plan" }, review: true } } };
    const view = (activeTurnId?: string) => renderToStaticMarkup(<ConversationTranscript agentName="Antigravity" avatar={<span />} onCheckHealth={() => undefined} onCopy={() => undefined}
      onOpenReference={() => undefined} onReply={() => undefined} activeTurnId={activeTurnId}
      turns={[turn({ turnId: "t1", segments: [plan], terminalStatus: "completed" }), turn({ turnId: "t2", segments: [plan], terminalStatus: activeTurnId ? undefined : "completed" })]} workspacePath="/w" />);
    expect(view().match(/>Proceed</g)).toHaveLength(1);
    expect(view("t2")).not.toContain(">Proceed<");
  });

  it("puts what was sent before the Agent did anything straight under the prompt", () => {
    const html = render([turn({
      turnId: "t1",
      steeredPrompts: ["and be brief"],
      segments: [{ type: "steered", key: "steered:2", prompt: "and be brief" }, { type: "text", key: "text:3", text: "Done." }],
      assistantText: "Done.",
      terminalStatus: "completed",
    })]);
    expect(html.indexOf("and be brief")).toBeLessThan(html.indexOf("Done."));
    expect(html).not.toContain("agent-message-part");
  });

  it("shows working dots between steps of the running turn, not while a tool runs", () => {
    const between = render([turn({
      turnId: "t1",
      segments: [{ type: "tool", key: "tool:c1", tool: { id: "c1", title: "ls", status: "completed" } }],
    })], "t1");
    expect(between).toContain("thinking-row");
    const running = render([turn({
      turnId: "t1",
      segments: [{ type: "tool", key: "tool:c1", tool: { id: "c1", title: "ls", status: "in_progress" } }],
    })], "t1");
    expect(running).not.toContain("thinking-row");
  });

  /**
   * The dots could be a set, each Agent's own mark.
   * It is the turn at work that moves, in the same gaps the dots filled; a
   * command Synchord itself answers is no Agent's, and keeps the dots.
   */
  it("moves the Agent's own mark where the dots were, on the turn at work only", () => {
    const between = (partial: Partial<RenderedTurn> = {}) => [
      turn({ turnId: "t0", segments: [{ type: "text", key: "text:1", text: "Earlier." }], assistantText: "Earlier.", terminalStatus: "completed" }),
      turn({ turnId: "t1", segments: [{ type: "tool", key: "tool:c1", tool: { id: "c1", title: "ls", status: "completed" } }], ...partial }),
    ];
    const show = (turns: RenderedTurn[], activeTurnId?: string) => renderToStaticMarkup(
      <ConversationTranscript activeTurnId={activeTurnId} agent="muse" agentName="Muse Code" avatar={<span />} onCheckHealth={() => undefined}
        onCopy={() => undefined} onOpenReference={() => undefined} turns={turns} workspacePath="/w" />,
    );
    const working = show(between(), "t1");
    expect(working.match(/class="agent-working"/g)).toHaveLength(1);
    expect(working).toContain('data-agent="muse"');
    expect(working).not.toContain("thinking-row");
    // Not while a tool shows its own progress, and not once the turn has ended.
    expect(show(between({ segments: [{ type: "tool", key: "tool:c1", tool: { id: "c1", title: "ls", status: "in_progress" } }] }), "t1")).not.toContain("agent-working");
    expect(show(between({ terminalStatus: "completed" }))).not.toContain("agent-working");
    const command = show(between({ commandOutput: true }), "t1");
    expect(command).toContain("thinking-row");
    expect(command).not.toContain("agent-working");
  });

  it("says a finished turn had no text only when it did nothing else either", () => {
    const toolsOnly = render([turn({
      turnId: "t1",
      terminalStatus: "completed",
      segments: [{ type: "tool", key: "tool:c1", tool: { id: "c1", title: "ls", status: "completed" } }],
    })]);
    expect(toolsOnly).not.toContain("empty-response");
    const nothing = render([turn({ turnId: "t2", terminalStatus: "completed", producedNothing: true })]);
    expect(nothing).toContain("produced-nothing");
  });

  it("labels Synchord's own command output as Synchord's", () => {
    const html = render([turn({
      turnId: "t1",
      prompt: "/status",
      commandOutput: true,
      segments: [{ type: "text", key: "text:2", text: "### Codex status" }],
      assistantText: "### Codex status",
      terminalStatus: "completed",
    })]);
    expect(html).toContain("Synchord");
    expect(html).not.toContain("test-avatar");
  });
});
