import { describe, expect, it } from "vitest";
import type { SessionEvent } from "./generated/SessionEvent";
import type { SessionEventKind } from "./generated/SessionEventKind";
import { canonicalTextEvents } from "./transcriptText";
import { projectRenderedTurns } from "./sessionHydration";
import { sessionExportMarkdown } from "./sessionExport";
import { findInTranscript } from "./transcriptSearch";
import { workflowTurns } from "./workflowPresentation";
import { phaseFromEvent } from "./machineStatus";

const row = (seq: number, turnId: string, event: SessionEventKind): SessionEvent => ({ sessionId: "s", seq, turnId, event });

describe("authoritative text revisions", () => {
  const events = [
    row(1, "a", { type: "turn_started", prompt: "task", attachments: [] }),
    row(2, "a", { type: "agent_message_chunk", text: "obsolete " }),
    row(3, "a", { type: "agent_message_chunk", text: "answer" }),
    row(4, "a", { type: "agent_thought_chunk", text: "old thought" }),
    row(5, "a", { type: "agent_message_snapshot", text: "correct" }),
    row(6, "a", { type: "agent_message_chunk", text: " answer" }),
    row(7, "a", { type: "agent_thought_snapshot", text: "visible summary" }),
    row(8, "a", { type: "turn_completed", status: "completed", stop_reason: "done" }),
  ];

  it("keeps rendering, search, export and review results in agreement", () => {
    const rendered = projectRenderedTurns([{ turnId: "a", prompt: "task", attachments: [] }], events)[0];
    expect(rendered.assistantText).toBe("correct answer");
    expect(rendered.thoughtText).toBe("visible summary");
    expect(workflowTurns(events)[0].response).toBe("correct answer");
    expect(findInTranscript(events, "obsolete")).toEqual([]);
    expect(findInTranscript(events, "correct answer")).toHaveLength(1);
    const exported = sessionExportMarkdown("Muse Code", events);
    expect(exported).toContain("correct");
    expect(exported).not.toContain("obsolete");
    expect(exported).not.toContain("old thought");
    expect(events[1].event).toEqual({ type: "agent_message_chunk", text: "obsolete " });
    expect(phaseFromEvent({ type: "agent_message_snapshot", text: "revised" })).toBe("message");
  });

  it("handles empty replacement without changing other turns or channels", () => {
    const source = [
      row(1, "a", { type: "agent_message_chunk", text: "erase" }),
      row(2, "b", { type: "agent_message_chunk", text: "keep" }),
      row(3, "a", { type: "agent_thought_chunk", text: "thought" }),
      row(4, "a", { type: "agent_message_snapshot", text: "" }),
    ];
    const visible = canonicalTextEvents(source);
    expect(visible.map((x) => "text" in x.event ? x.event.text : "")).toEqual(["", "keep", "thought"]);
    expect(findInTranscript(source, "erase")).toEqual([]);
    expect(findInTranscript(source, "keep")).toHaveLength(1);
  });
});
