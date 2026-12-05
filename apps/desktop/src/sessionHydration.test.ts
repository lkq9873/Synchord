import { describe, expect, it } from "vitest";

import { adoptStartedTurn, adoptTurn, appendSessionEvent, conversationTurnsFromEvents, mergeSessionEvents, projectRenderedTurns, readAllSessionEvents, type RenderedTurnCache } from "./sessionHydration";
import type { SessionEvent } from "./generated/SessionEvent";
import { sessionExportMarkdown } from "./sessionExport";

function event(partial: Partial<SessionEvent> & Pick<SessionEvent, "event">): SessionEvent {
  return {
    sessionId: "session-1",
    seq: 1,
    ...partial,
  };
}

describe("sessionHydration", () => {
  it("marks the turns a rewind took out of the Agent's conversation, and only those", () => {
    const started = (seq: number, turnId: string, prompt: string) => event({ seq, turnId, event: { type: "turn_started", prompt, attachments: [] } });
    const events = [
      started(1, "one", "first"),
      started(2, "two", "second"),
      started(3, "three", "third"),
      event({ seq: 4, event: { type: "conversation_rewound", to_before: "two" } }),
      started(5, "four", "second, again"),
      // A later rewind further back takes the newer turn out too.
      started(6, "five", "fifth"),
      event({ seq: 7, event: { type: "conversation_rewound", to_before: "five" } }),
    ];
    const turns = conversationTurnsFromEvents(events);
    const rendered = projectRenderedTurns(turns, events, new Map());
    expect(rendered.map((turn) => [turn.turnId, Boolean(turn.rewound)])).toEqual([
      ["one", false], ["two", true], ["three", true], ["four", false], ["five", true],
    ]);
    // A turn rewound since it was last drawn is drawn again.
    const cache: RenderedTurnCache = new Map();
    const before = projectRenderedTurns(turns, events.slice(0, 3), cache);
    const after = projectRenderedTurns(turns, events.slice(0, 4), cache);
    expect(before[1].rewound).toBeUndefined();
    expect(after[1]).not.toBe(before[1]);
    expect(after[1].rewound).toBe(true);
  });

  it("returns a turn whose events did not change as the same object, so only the changed one redraws", () => {
    const events = [
      event({ seq: 1, turnId: "one", event: { type: "turn_started", prompt: "first", attachments: [] } }),
      event({ seq: 2, turnId: "one", event: { type: "agent_message_chunk", text: "done" } }),
      event({ seq: 3, turnId: "two", event: { type: "turn_started", prompt: "second", attachments: [] } }),
      event({ seq: 4, turnId: "two", event: { type: "agent_message_chunk", text: "wor" } }),
    ];
    const turns = conversationTurnsFromEvents(events);
    const cache: RenderedTurnCache = new Map();
    const before = projectRenderedTurns(turns, events, cache);
    const chunk = event({ seq: 5, turnId: "two", event: { type: "agent_message_chunk", text: "king" } });
    const after = projectRenderedTurns(turns, [...events, chunk], cache);
    expect(after[0]).toBe(before[0]);
    expect(after[1]).not.toBe(before[1]);
    expect(after[1].assistantText).toBe("working");
    // A replaced tool event, with the same number of events, is a change too.
    const tool = (seq: number, status: "in_progress" | "completed") => event({ seq, turnId: "two", event: { type: "tool_call", tool_call_id: "t", title: "ls", status } });
    const running = projectRenderedTurns(turns, [...events, tool(6, "in_progress")], cache);
    const finished = projectRenderedTurns(turns, [...events, tool(7, "completed")], cache);
    expect(finished[1]).not.toBe(running[1]);
    // Only the conversation's turns are kept.
    projectRenderedTurns(turns.slice(1), events.slice(2), cache);
    expect([...cache.keys()]).toEqual(["two"]);
  });

  it("replays explicit skill selections and steering without inferring skills from old slash text", () => {
    const skill = { reference: { sessionId: "session-1", id: "plugin:review" }, name: "review", kind: "skill" as const, source: "plugin:reviewer" };
    const events = [
      event({ seq: 1, turnId: "one", event: { type: "turn_started", prompt: "arguments", attachments: [], skill } }),
      event({ seq: 2, turnId: "one", event: { type: "turn_steered", prompt: "again", skill } }),
      event({ seq: 3, turnId: "old", event: { type: "turn_started", prompt: "/review ordinary old text", attachments: [] } }),
    ];
    const turns = projectRenderedTurns(conversationTurnsFromEvents(events), events);
    expect(turns[0].skill).toEqual(skill);
    expect(turns[0].steeredSkills).toEqual([skill]);
    expect(turns[1].skill).toBeUndefined();
    const exported = sessionExportMarkdown("Codex", events);
    expect(exported).toContain("You: /review arguments");
    expect(exported).toContain("plugin:reviewer");
    const early = adoptTurn([], { turnId: "one", prompt: "arguments", attachments: [] });
    expect(adoptStartedTurn(early, events[0])[0].skill).toEqual(skill);
  });

  it("marks a turn the service's stopping ended, recorded when the conversation was opened again", () => {
    const raw: SessionEvent[] = [
      event({ seq: 1, turnId: "cut", event: { type: "turn_started", prompt: "build it", attachments: [] } }),
      event({ seq: 2, turnId: "cut", event: { type: "turn_completed", status: "cancelled", stop_reason: "service_interrupted" } }),
      event({ seq: 3, turnId: "stopped", event: { type: "turn_started", prompt: "again", attachments: [] } }),
      event({ seq: 4, turnId: "stopped", event: { type: "turn_completed", status: "cancelled", stop_reason: "cancelled" } }),
    ];
    const turns = projectRenderedTurns(conversationTurnsFromEvents(raw), raw);
    expect(turns.map((turn) => [turn.terminalStatus, turn.interrupted])).toEqual([["cancelled", true], ["cancelled", undefined]]);
  });

  it("retains recorded total duration through replay without inventing time for old turns", () => {
    const raw: SessionEvent[] = [
      event({ seq: 1, turnId: "new", event: { type: "turn_started", prompt: "inspect", attachments: [] } }),
      event({ seq: 2, turnId: "new", event: { type: "turn_timing", started_at_unix_ms: 1000 } }),
      event({ seq: 3, turnId: "new", event: { type: "turn_timing", started_at_unix_ms: 1000, elapsed_ms: 578000 } }),
      event({ seq: 4, turnId: "new", event: { type: "turn_completed", status: "cancelled", stop_reason: "stopped" } }),
      event({ seq: 5, turnId: "old", event: { type: "turn_started", prompt: "old", attachments: [] } }),
    ];
    const project = (events: SessionEvent[]) => projectRenderedTurns(conversationTurnsFromEvents(events), events);
    expect(project(raw).map((turn) => turn.timing)).toEqual([{ startedAtUnixMs: 1000, elapsedMs: 578000 }, undefined]);
    expect(project(raw.reduce(appendSessionEvent, [] as SessionEvent[]))).toEqual(project(mergeSessionEvents(raw.slice(0, 3), raw.slice(2))));
  });
  it("replaces cumulative turn diffs without double-counting, leaking across turns or losing empty results", async () => {
    const start = (seq: number, turnId: string) => event({ seq, turnId, event: { type: "turn_started", prompt: "edit", attachments: [] } });
    const diff = (seq: number, turnId: string, text?: string) => event({ seq, turnId, event: { type: "turn_diff_updated", diff: text === undefined ? undefined : { text } } });
    const raw = [start(1, "one"), diff(2, "one", "first"), diff(3, "one", "final"), start(4, "two"), diff(5, "two", "temporary"), diff(6, "two", ""), diff(7, "two")];
    const project = (events: SessionEvent[]) => projectRenderedTurns(conversationTurnsFromEvents(events), events).map((turn) => turn.diff);
    const expected = [{ text: "final" }, { text: "" }];
    expect(project(raw)).toEqual(expected);
    expect(project(raw.reduce(appendSessionEvent, [] as SessionEvent[]))).toEqual(expected);
    expect(project(mergeSessionEvents(raw.slice(0, 5), raw.slice(3)))).toEqual(expected);
    const replayed = await readAllSessionEvents("session-1", async (afterSeq) => afterSeq === 0
      ? { events: raw.slice(0, 4), hasMore: true } : { events: raw.slice(4), hasMore: false });
    expect(project(replayed)).toEqual(expected);
    expect(replayed.filter((event) => event.event.type === "turn_diff_updated")).toHaveLength(2);
    const missing = start(8, "no-report");
    expect(project([...raw, missing])[2]).toBeUndefined();
  });

  it("keeps one command in place while replacing bounded live output and replaying cancellation", () => {
    const start = event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "test", attachments: [] } });
    const command = (seq: number, text: string, turnId = "t1"): SessionEvent => event({ seq, turnId, event: {
      type: "tool_call", tool_call_id: "reused-id", title: "check", status: "in_progress", kind: "execute",
      detail: { type: "command", command: "check", output: { text } },
    } });
    const raw = [start, command(2, "first"), event({ seq: 3, turnId: "t1", event: { type: "agent_message_chunk", text: "Still working." } })];
    for (let seq = 4; seq < 104; seq += 1) raw.push(command(seq, `output ${seq}`));
    raw.push(event({ seq: 104, turnId: "t1", event: { type: "tool_call", tool_call_id: "reused-id", title: "check", status: "cancelled" } }));
    raw.push(command(105, "different turn", "t2"));
    const live = raw.reduce(appendSessionEvent, [] as SessionEvent[]);
    expect(live).toHaveLength(5);
    const turns = conversationTurnsFromEvents(raw);
    const project = (events: SessionEvent[]) => projectRenderedTurns(turns, events)[0].segments;
    expect(project(live)).toEqual(project(raw));
    expect(project(mergeSessionEvents(raw.slice(0, 60), raw.slice(55)))).toEqual(project(raw));
    const [tool, prose] = project(live);
    expect(prose.type).toBe("text");
    expect(tool.type === "tool" && tool.tool.status).toBe("cancelled");
    expect(tool.type === "tool" && tool.tool.detail).toEqual({ type: "command", command: "check", output: { text: "output 103" } });
  });

  it("uses the final command output as a replacement, including an empty result", () => {
    const start = event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "test", attachments: [] } });
    const running = event({ seq: 2, turnId: "t1", event: { type: "tool_call", tool_call_id: "cmd", title: "check", status: "in_progress", detail: { type: "command", command: "check", output: { text: "preview" } } } });
    const done = event({ seq: 3, turnId: "t1", event: { type: "tool_call", tool_call_id: "cmd", title: "check", status: "completed", detail: { type: "command", command: "check", exit_code: 0 } } });
    const rendered = projectRenderedTurns(conversationTurnsFromEvents([start]), [start, running, done].reduce(appendSessionEvent, [] as SessionEvent[]));
    const tool = rendered[0].segments[0];
    expect(tool.type === "tool" && tool.tool.detail).toEqual({ type: "command", command: "check", exit_code: 0 });
  });
  it("rebuilds conversation turns from turn_started events", () => {
    const turns = conversationTurnsFromEvents([
      event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "hello", attachments: [] } }),
      event({ seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "hi" } }),
      event({ seq: 3, turnId: "t2", event: { type: "turn_started", prompt: "/usage", attachments: [] } }),
    ]);
    expect(turns).toEqual([
      { turnId: "t1", prompt: "hello", attachments: [] },
      { turnId: "t2", prompt: "/usage", attachments: [] },
    ]);
  });

  it("keeps a turn the Agent began itself apart from the user's own", () => {
    const origin = { type: "background_task" as const, summary: "Background command completed" };
    const turns = conversationTurnsFromEvents([
      event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "run it in the background", attachments: [] } }),
      event({ seq: 2, turnId: "t2", event: { type: "turn_started", prompt: "", attachments: [], origin } }),
    ]);
    expect(turns).toEqual([
      { turnId: "t1", prompt: "run it in the background", attachments: [] },
      { turnId: "t2", prompt: "", attachments: [], origin },
    ]);
    const adopted = adoptStartedTurn([], event({ seq: 2, turnId: "t2", event: { type: "turn_started", prompt: "", attachments: [], origin } }));
    expect(adopted[0].origin).toEqual(origin);
    const markdown = sessionExportMarkdown("Claude Code", [
      event({ seq: 2, turnId: "t2", event: { type: "turn_started", prompt: "", attachments: [], origin } }),
      event({ seq: 3, turnId: "t2", event: { type: "agent_message_chunk", text: "All tests passed." } }),
      event({ seq: 4, turnId: "t2", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } }),
    ]);
    expect(markdown).toContain("Background command completed");
    expect(markdown).not.toContain("You: ");
  });

  it("exports prompts and agent text as markdown", () => {
    const markdown = sessionExportMarkdown("Codex", [
      event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "hello", attachments: [] } }),
      event({ seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "world" } }),
      event({ seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } }),
    ]);
    expect(markdown).toContain("You: hello");
    expect(markdown).toContain("world");
    expect(markdown).toContain("Status: completed");
  });

  it("merges live events that arrive during replay by sequence", () => {
    const replayed = [event({ seq: 1, event: { type: "agent_message_chunk", text: "one" } })];
    const live = [
      event({ seq: 3, event: { type: "agent_message_chunk", text: "three" } }),
      event({ seq: 2, event: { type: "agent_message_chunk", text: "two" } }),
      event({ seq: 1, event: { type: "agent_message_chunk", text: "duplicate" } }),
    ];
    expect(mergeSessionEvents(replayed, live).map((item) => item.seq)).toEqual([1, 2, 3]);
  });

  it("rejects replay pagination that does not advance", async () => {
    await expect(readAllSessionEvents("session-1", async () => ({
      events: [event({ seq: 1, event: { type: "agent_message_chunk", text: "stuck" } })],
      hasMore: true,
    }))).rejects.toThrow("without returning progress");
  });

  /**
   * `turn.start` has a 15-second Desktop ceiling and a Git mutation can hold
   * `agentd`'s global session gate for the full 45-second budget, so the
   * response can be abandoned while the request runs. Everything the live view
   * needs used to come from that response alone, so the Agent's whole reply
   * rendered nowhere and the Stop control never appeared.
   */
  it("adopts a turn the Agent announced when its response was abandoned", () => {
    const started = event({
      seq: 4,
      turnId: "t9",
      event: { type: "turn_started", prompt: "review this", attachments: [{ name: "notes.txt", mediaType: "text/plain", sizeBytes: 5 }] },
    });
    expect(adoptStartedTurn([], started)).toEqual([
      { turnId: "t9", prompt: "review this", attachments: [{ name: "notes.txt", mediaType: "text/plain", sizeBytes: 5 }] },
    ]);
  });

  it("does not duplicate a turn the response already delivered", () => {
    const started = event({ seq: 4, turnId: "t9", event: { type: "turn_started", prompt: "again", attachments: [] } });
    const existing = [{ turnId: "t9", prompt: "again", attachments: [] }];
    // The event normally arrives before the response it duplicates, so this is
    // the ordinary path rather than the exceptional one.
    expect(adoptStartedTurn(existing, started)).toBe(existing);
  });

  it("ignores events that do not start a turn", () => {
    const turns = [{ turnId: "t1", prompt: "hi", attachments: [] }];
    expect(adoptStartedTurn(turns, event({ seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "x" } }))).toBe(turns);
    expect(adoptStartedTurn(turns, event({ seq: 3, event: { type: "turn_started", prompt: "no id", attachments: [] } }))).toBe(turns);
  });

  /**
   * Reported in use, once steering finally worked: the answer appeared inside
   * the running turn and the message that asked for it did not appear at all,
   * so a delivered steer and a silently dropped one looked the same.
   */
  // Muse Code's retract was retired on 2026-10-12 (it never landed in time
  // through the desktop); a turn recorded before then reads as the stopped
  // turn it ended as.
  it("reads a turn recorded as taken back as the stopped turn it was", () => {
    const rendered = projectRenderedTurns(
      [{ turnId: "t1", prompt: "make it blue", attachments: [] }, { turnId: "t2", prompt: "and green", attachments: [] }],
      [
        event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "make it blue", attachments: [] } }),
        event({ seq: 2, turnId: "t1", event: { type: "turn_retracted", prompt: "make it blue" } }),
        event({ seq: 3, turnId: "t1", event: { type: "turn_completed", status: "cancelled", stop_reason: "cancelled" } }),
        event({ seq: 4, turnId: "t2", event: { type: "turn_started", prompt: "and green", attachments: [] } }),
        event({ seq: 5, turnId: "t2", event: { type: "turn_completed", status: "cancelled", stop_reason: "cancelled" } }),
      ],
    );
    expect(rendered.map((turn) => turn.terminalStatus)).toEqual(["cancelled", "cancelled"]);
    expect("retracted" in rendered[0]).toBe(false);
  });

  it("keeps a steered prompt with the turn it was injected into", () => {
    const rendered = projectRenderedTurns(
      [
        { turnId: "t1", prompt: "count to fifty", attachments: [] },
        { turnId: "t2", prompt: "unrelated", attachments: [] },
      ],
      [
        event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "count to fifty", attachments: [] } }),
        event({ seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "one" } }),
        event({ seq: 3, turnId: "t1", event: { type: "turn_steered", prompt: "stop, what is 2^10" } }),
        event({ seq: 4, turnId: "t2", event: { type: "turn_steered", prompt: "OTHER TURN" } }),
        event({ seq: 5, turnId: "t1", event: { type: "turn_steered", prompt: "and 3^5" } }),
        event({ seq: 6, turnId: "t1", event: { type: "agent_message_chunk", text: "1024" } }),
      ],
    );
    expect(rendered[0].steeredPrompts).toEqual(["stop, what is 2^10", "and 3^5"]);
    expect(rendered[1].steeredPrompts).toEqual(["OTHER TURN"]);
    // A steered prompt is the user's, never folded into the agent's reply.
    expect(rendered[0].assistantText).toBe("one1024");
    // Each has its place in the Agent's work: what was said before it stays
    // above, what is said after begins a new part under it (at the top of the turn it read as not sent).
    expect(rendered[0].segments.map((segment) => segment.type === "steered" ? `> ${segment.prompt}` : segment.type === "text" ? segment.text : segment.type))
      .toEqual(["one", "> stop, what is 2^10", "> and 3^5", "1024"]);
    // And it is not mistaken for the turn having produced nothing.
    expect(projectRenderedTurns(
      [{ turnId: "t1", prompt: "hi", attachments: [] }],
      [
        event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "hi", attachments: [] } }),
        event({ seq: 2, turnId: "t1", event: { type: "turn_steered", prompt: "actually" } }),
        event({ seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } }),
      ],
    )[0].producedNothing).toBe(true);
  });

  describe("a turn that produced nothing", () => {
    const turns = [{ turnId: "t1", prompt: "hi", attachments: [] }];
    const started = event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "hi", attachments: [] } });
    const completed = event({ seq: 9, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } });
    const only = (...between: SessionEvent[]) => projectRenderedTurns(turns, [started, ...between, completed])[0];

    /**
     * The reported case. Claude Code's OAuth session had expired; its ACP
     * wrapper recognises auth failures by matching the literal text
     * `Please run /login`, and the different wording it actually emitted
     * escaped into the ordinary lane. The turn arrived as `completed` with no
     * content at all, and the workbench called that "no text output".
     */
    it("is flagged when the turn carried no content and no error", () => {
      expect(only().producedNothing).toBe(true);
    });

    /**
     * Not a silent failure, and saying so would cry wolf on an ordinary turn:
     * a turn that only ran tools, or only thought, produced something.
     */
    it("is not flagged when the turn produced anything at all", () => {
      expect(only(event({ seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "hi" } })).producedNothing).toBe(false);
      expect(only(event({ seq: 2, turnId: "t1", event: { type: "agent_thought_chunk", text: "hmm" } })).producedNothing).toBe(false);
      expect(only(event({ seq: 2, turnId: "t1", event: { type: "command_output", text: "out" } })).producedNothing).toBe(false);
      expect(only(event({ seq: 2, turnId: "t1", event: { type: "tool_call", tool_call_id: "c1", title: "Read", status: "completed" } })).producedNothing).toBe(false);
    });

    /** A turn that already explains itself does not need this on top. */
    it("is not flagged when the turn failed or already reported an error", () => {
      expect(projectRenderedTurns(turns, [started,
        event({ seq: 9, turnId: "t1", event: { type: "turn_completed", status: "failed", stop_reason: "boom" } }),
      ])[0].producedNothing).toBe(false);
      expect(only(event({ seq: 2, turnId: "t1", event: { type: "protocol_error", message: "boom" } })).producedNothing).toBe(false);
    });

    /** A turn still running has produced nothing *yet*; that is the spinner. */
    it("is not flagged before the turn ends", () => {
      expect(projectRenderedTurns(turns, [started])[0].producedNothing).toBe(false);
    });
  });

  it("assembles a turn from its own events only", () => {
    const rendered = projectRenderedTurns(
      [
        { turnId: "t1", prompt: "one", attachments: [] },
        { turnId: "t2", prompt: "two", attachments: [] },
      ],
      [
        event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "one", attachments: [] } }),
        event({ seq: 2, turnId: "t1", event: { type: "agent_thought_chunk", text: "hmm" } }),
        event({ seq: 3, turnId: "t1", event: { type: "agent_message_chunk", text: "he" } }),
        event({ seq: 4, turnId: "t2", event: { type: "agent_message_chunk", text: "OTHER" } }),
        event({ seq: 5, turnId: "t1", event: { type: "agent_message_chunk", text: "llo" } }),
        event({ seq: 6, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } }),
      ],
    );
    expect(rendered[0].assistantText).toBe("hello");
    expect(rendered[0].thoughtText).toBe("hmm");
    expect(rendered[0].terminalStatus).toBe("completed");
    expect(rendered[0].errorMessage).toBeUndefined();
    expect(rendered[0].commandOutput).toBe(false);
    expect(rendered[1].assistantText).toBe("OTHER");
  });

  it("prefers the last protocol error, and falls back to a failed stop reason", () => {
    const failed = projectRenderedTurns(
      [{ turnId: "t1", prompt: "p", attachments: [] }],
      [
        event({ seq: 1, turnId: "t1", event: { type: "protocol_error", message: "first" } }),
        event({ seq: 2, turnId: "t1", event: { type: "protocol_error", message: "last" } }),
        event({ seq: 3, turnId: "t1", event: { type: "turn_completed", status: "failed", stop_reason: "agent_exited" } }),
      ],
    );
    expect(failed[0].errorMessage).toBe("last");
    expect(failed[0].actionableError).toBeDefined();

    const stopReason = projectRenderedTurns(
      [{ turnId: "t1", prompt: "p", attachments: [] }],
      [event({ seq: 1, turnId: "t1", event: { type: "turn_completed", status: "failed", stop_reason: "quota exhausted" } })],
    );
    expect(stopReason[0].errorMessage).toBe("quota exhausted");

    // A completed turn's stop reason is not an error.
    const completed = projectRenderedTurns(
      [{ turnId: "t1", prompt: "p", attachments: [] }],
      [event({ seq: 1, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } })],
    );
    expect(completed[0].errorMessage).toBeUndefined();

    // A `!` command Synchord ran: its row says how it ended, its turn no error of its own,
    // and no Agent holds it to rewind to.
    for (const reason of ["synchord_user_shell", "shell_failed", "shell_approval_refused", "shell_cancelled"]) {
      const shell = projectRenderedTurns(
        [{ turnId: "t1", prompt: "! false", attachments: [] }],
        [
          event({ seq: 1, turnId: "t1", event: { type: "tool_call", tool_call_id: "shell-1", title: "Run shell command", status: "failed", kind: "execute", detail: { type: "command", command: "false", cwd: "/repo", exit_code: 1 } } }),
          event({ seq: 2, turnId: "t1", event: { type: "turn_completed", status: "failed", stop_reason: reason } }),
        ],
      );
      expect(shell[0].terminalStatus, reason).toBe("failed");
      expect(shell[0].errorMessage, reason).toBeUndefined();
      expect(shell[0].synchordShell, reason).toBe(true);
    }
    // Codex's own `!` turn ends as its turns do, and rewinds.
    const codexShell = projectRenderedTurns(
      [{ turnId: "t1", prompt: "! ls", attachments: [] }],
      [event({ seq: 1, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } })],
    );
    expect(codexShell[0].synchordShell).toBeUndefined();
  });

  // Codex reconnected mid-turn ("Reconnecting... 2/5", journaled
  // as a protocol error before agentd read its `willRetry`), went on for two
  // hours and completed, and the turn read "Agent 运行失败".
  it("does not take an error the Agent went on from for the turn's failure", () => {
    const went = projectRenderedTurns(
      [{ turnId: "t1", prompt: "p", attachments: [] }],
      [
        event({ seq: 1, turnId: "t1", event: { type: "protocol_error", message: "Reconnecting... 2/5" } }),
        event({ seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "done" } }),
        event({ seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "completed" } }),
      ],
    );
    expect(went[0].errorMessage).toBeUndefined();
    expect(went[0].actionableError).toBeUndefined();

    // Gone on from, then failed for another reason: that reason, not the old error.
    const later = projectRenderedTurns(
      [{ turnId: "t1", prompt: "p", attachments: [] }],
      [
        event({ seq: 1, turnId: "t1", event: { type: "protocol_error", message: "Reconnecting... 2/5" } }),
        event({ seq: 2, turnId: "t1", event: { type: "tool_call", tool_call_id: "c1", title: "Run", status: "completed" } }),
        event({ seq: 3, turnId: "t1", event: { type: "protocol_error", message: "You've hit your usage limit." } }),
        event({ seq: 4, turnId: "t1", event: { type: "turn_completed", status: "failed", stop_reason: "You've hit your usage limit." } }),
      ],
    );
    expect(later[0].errorMessage).toBe("You've hit your usage limit.");
    expect(later[0].actionableError).toMatchObject({ issue: "quotaReached" });

    // An error with nothing of the Agent's after it still reads as one, even in a turn that says it completed.
    const ended = projectRenderedTurns(
      [{ turnId: "t1", prompt: "p", attachments: [] }],
      [
        event({ seq: 1, turnId: "t1", event: { type: "agent_message_chunk", text: "reply" } }),
        event({ seq: 2, turnId: "t1", event: { type: "protocol_error", message: "UNAVAILABLE (code 503): No capacity available for model" } }),
        event({ seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "completed" } }),
      ],
    );
    expect(ended[0].errorMessage).toBe("UNAVAILABLE (code 503): No capacity available for model");
  });

  it("counts command output as assistant text and marks it", () => {
    const rendered = projectRenderedTurns(
      [{ turnId: "t1", prompt: "/usage", attachments: [] }],
      [event({ seq: 1, turnId: "t1", event: { type: "command_output", text: "usage" } })],
    );
    expect(rendered[0].assistantText).toBe("usage");
    expect(rendered[0].commandOutput).toBe(true);
  });

  /**
   * This recomputes on every streamed chunk, because `setEvents` builds a new
   * array each time. Filtering the whole event list once per turn made that
   * O(turns x events): measured at 3.47ms per render for 50 turns, 10.65ms at
   * 100 and 33.89ms at 200, so a 120-chunk answer arriving in a 200-turn
   * session cost about 4.1s of main thread in this one memo.
   *
   * The assertion is the growth ratio rather than a time budget. A first
   * version used an absolute 1500ms and the quadratic implementation passed it
   * comfortably -- 20 runs at 200 turns is only ~680ms -- so it asserted
   * nothing. Doubling the conversation should roughly double the work; a
   * quadratic pass quadruples it.
   */
  it("does not grow quadratically with conversation length", () => {
    function build(turnCount: number) {
      const turns = [];
      const events = [];
      let seq = 0;
      for (let index = 0; index < turnCount; index += 1) {
        const turnId = `t${index}`;
        turns.push({ turnId, prompt: "p", attachments: [] });
        seq += 1;
        events.push(event({ seq, turnId, event: { type: "turn_started", prompt: "p", attachments: [] } }));
        for (let chunk = 0; chunk < 120; chunk += 1) {
          seq += 1;
          events.push(event({ seq, turnId, event: { type: "agent_message_chunk", text: "word " } }));
        }
        seq += 1;
        events.push(event({ seq, turnId, event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } }));
      }
      return { turns, events };
    }
    function measure(turnCount: number): number {
      const { turns, events } = build(turnCount);
      projectRenderedTurns(turns, events);
      const started = performance.now();
      for (let run = 0; run < 20; run += 1) projectRenderedTurns(turns, events);
      return performance.now() - started;
    }
    const small = Math.max(measure(150), 1);
    const large = measure(300);
    expect(large / small, `150 turns took ${small.toFixed(1)}ms, 300 took ${large.toFixed(1)}ms`)
      .toBeLessThan(3);
  });
});
describe("a turn is added to the transcript once", () => {
  /**
   * Reported three times as one message arriving as two. The durable snapshot
   * never held two turns -- Muse's failed session had exactly one, while the
   * screen showed two identical failures -- so nothing was ever sent twice.
   * The transcript drew it twice.
   *
   * Two paths add the same turn: the `turn.start` response, and the
   * `turn_started` event agentd emits *before* it answers. Only the event path
   * checked. Whenever the notification won the race, which is the normal
   * order, the response appended a second entry with the same id.
   */
  const turn = { turnId: "t1", prompt: "你好你是谁", attachments: [] };

  it("refuses a turn id it already has, whichever path brings it", () => {
    expect(adoptTurn([], turn)).toEqual([turn]);
    expect(adoptTurn([turn], { ...turn, prompt: "same id, later text" })).toEqual([turn]);
    expect(adoptTurn([turn], { ...turn, turnId: "t2" })).toHaveLength(2);
  });

  it("gives the same answer whether the event or the response arrives first", () => {
    const started = {
      sessionId: "s", seq: 1, turnId: "t1",
      event: { type: "turn_started", prompt: "你好你是谁", attachments: [] },
    } as unknown as SessionEvent;

    const eventFirst = adoptTurn(adoptStartedTurn([], started), turn);
    const responseFirst = adoptStartedTurn(adoptTurn([], turn), started);
    expect(eventFirst).toHaveLength(1);
    expect(responseFirst).toHaveLength(1);
    expect(eventFirst.map((entry) => entry.turnId)).toEqual(responseFirst.map((entry) => entry.turnId));
  });
});


describe("native retry progress", () => {
  const start = event({seq:1, turnId:"retry-turn", event:{type:"turn_started",prompt:"What model are you?",attachments:[]}});
  const retry = event({seq:2, turnId:"retry-turn", event:{type:"turn_retry_scheduled",attempt:1,next_attempt:2,max_attempts:5,delay_ms:60000,reason:"HTTP 503 service unavailable"}});
  const project = (events: SessionEvent[]) => projectRenderedTurns(conversationTurnsFromEvents(events), events)[0];

  it("restores native backoff as progress without inventing a reply or terminal failure", () => {
    const turn = project([start,retry]);
    expect(turn.retry).toEqual(retry.event);
    expect(turn.assistantText).toBe("");
    expect(turn.terminalStatus).toBeUndefined();
    expect(turn.actionableError).toBeUndefined();
    expect(sessionExportMarkdown("Muse Code",[start,retry])).toContain("next 2/5; scheduled delay 60000 ms. HTTP 503");
  });

  it("clears backoff when real output resumes, including a later authoritative text revision", () => {
    const text = event({seq:2,turnId:"retry-turn",event:{type:"agent_message_chunk",text:"partial"}});
    const laterRetry = {...retry,seq:3};
    expect(project([start,text,laterRetry]).retry).toBeDefined();
    const revision = event({seq:4,turnId:"retry-turn",event:{type:"agent_message_snapshot",text:"complete"}});
    expect(project([start,text,laterRetry,revision]).retry).toBeUndefined();
    expect(project([start,text,laterRetry,revision]).assistantText).toBe("complete");
  });

  it("clears progress on failure and exports the real failure reason", () => {
    const failed = event({seq:3,turnId:"retry-turn",event:{type:"turn_completed",status:"failed",stop_reason:"HTTP 429 too many requests"}});
    const turn = project([start,retry,failed]);
    expect(turn.retry).toBeUndefined();
    expect(turn.terminalStatus).toBe("failed");
    expect(turn.actionableError?.kind).toBe("quota");
    expect(sessionExportMarkdown("Muse Code",[start,retry,failed])).toContain("Reason: HTTP 429 too many requests");
  });
});

describe("an Agent that exits mid-turn", () => {
  const start = event({ seq: 1, turnId: "t9", event: { type: "turn_started", prompt: "refactor the parser", attachments: [] } });
  const exited = event({ seq: 2, turnId: "t9", event: { type: "agent_exited", exit_code: null } });
  const project = (events: SessionEvent[]) => projectRenderedTurns(conversationTurnsFromEvents(events), events)[0];

  it("ends the turn as failed because its process exited, not as still waiting", () => {
    const turn = project([start, exited]);
    expect(turn.terminalStatus).toBe("failed");
    expect(turn.actionableError?.kind).toBe("process");
  });

  it("leaves a turn that ended before its Agent exited as it ended", () => {
    const done = event({ seq: 2, turnId: "t9", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } });
    const turn = project([start, done, { ...exited, seq: 3 }]);
    expect(turn.terminalStatus).toBe("completed");
    expect(turn.actionableError).toBeUndefined();
  });
});

describe("turn timeline", () => {
  const start = event({ seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "fix the test", attachments: [] } });
  const project = (events: SessionEvent[]) => projectRenderedTurns(conversationTurnsFromEvents(events), events)[0];
  const command = (seq: number, status: "in_progress" | "failed" | "completed", withDetail = true) => event({
    seq,
    turnId: "t1",
    event: withDetail
      ? { type: "tool_call", tool_call_id: "c1", title: "cargo test", status, kind: "execute", detail: { type: "command", command: "cargo test" } }
      : { type: "tool_call", tool_call_id: "c1", title: "cargo test", status },
  });

  it("keeps the Agent's order: reasoning, a command, then the answer", () => {
    const turn = project([
      start,
      event({ seq: 2, turnId: "t1", event: { type: "agent_thought_chunk", text: "Look at " } }),
      event({ seq: 3, turnId: "t1", event: { type: "agent_thought_chunk", text: "the tests" } }),
      command(4, "in_progress"),
      event({ seq: 5, turnId: "t1", event: { type: "agent_message_chunk", text: "All " } }),
      event({ seq: 6, turnId: "t1", event: { type: "agent_message_chunk", text: "green." } }),
    ]);
    expect(turn.segments.map((segment) => segment.type)).toEqual(["thought", "tool", "text"]);
    expect(turn.segments[0]).toMatchObject({ text: "Look at the tests", key: "thought:2" });
    expect(turn.segments[2]).toMatchObject({ text: "All green.", key: "text:5" });
    // The whole channels stay available for copy, search, export and handoff.
    expect(turn.assistantText).toBe("All green.");
    expect(turn.thoughtText).toBe("Look at the tests");
  });

  it("updates a tool where it started and keeps a detail a later event omits", () => {
    const turn = project([
      start,
      command(2, "in_progress"),
      event({ seq: 3, turnId: "t1", event: { type: "agent_message_chunk", text: "Waiting on the tests." } }),
      command(4, "failed", false),
    ]);
    expect(turn.segments.map((segment) => segment.type)).toEqual(["tool", "text"]);
    expect(turn.segments[0]).toMatchObject({
      type: "tool",
      key: "tool:c1",
      tool: { status: "failed", kind: "execute", detail: { type: "command", command: "cargo test" } },
    });
  });

  it("shows one plan per turn where it first appeared, at its latest state", () => {
    const turn = project([
      start,
      event({ seq: 2, turnId: "t1", event: { type: "plan_updated", entries: [{ content: "Read", status: "in_progress" }, { content: "Fix", status: "pending" }] } }),
      event({ seq: 3, turnId: "t1", event: { type: "agent_message_chunk", text: "Reading." } }),
      event({ seq: 4, turnId: "t1", event: { type: "plan_updated", entries: [{ content: "Read", status: "completed" }, { content: "Fix", status: "in_progress" }], explanation: "Found it" } }),
    ]);
    expect(turn.segments.map((segment) => segment.type)).toEqual(["plan", "text"]);
    expect(turn.segments[0]).toMatchObject({
      key: "plan:2",
      explanation: "Found it",
      entries: [{ status: "completed" }, { status: "in_progress" }],
    });
  });

  it("keeps a notice where it arrived among the turn's work", () => {
    const turn = project([
      start,
      event({ seq: 2, turnId: "t1", event: { type: "notice", level: "warning", text: "Checks take longer." } }),
      command(3, "completed"),
      event({ seq: 4, turnId: "t1", event: { type: "agent_message_chunk", text: "Done." } }),
    ]);
    expect(turn.segments.map((segment) => segment.type)).toEqual(["notice", "tool", "text"]);
    expect(turn.segments[0]).toEqual({ type: "notice", key: "notice:2", level: "warning", text: "Checks take longer." });
    // A notice is not the Agent's reply.
    expect(turn.assistantText).toBe("Done.");
  });

  it("does not call a turn that only ran tools empty", () => {
    const turn = project([
      start,
      command(2, "completed"),
      event({ seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } }),
    ]);
    expect(turn.producedNothing).toBe(false);
    expect(turn.segments).toHaveLength(1);
  });

  it("puts an authoritative text revision where the text began, around its tools", () => {
    // Muse revises text after the fact; the revision replaces the text in its
    // original slot rather than moving it after the tool that followed.
    const turn = project([
      start,
      event({ seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "draft" } }),
      command(3, "completed"),
      event({ seq: 4, turnId: "t1", event: { type: "agent_message_snapshot", text: "final" } }),
    ]);
    expect(turn.segments.map((segment) => segment.type === "text" ? `text:${segment.text}` : segment.type)).toEqual(["text:final", "tool"]);
  });

  it("rebuilds the same timeline from a replayed journal", () => {
    const live = [
      start,
      command(2, "in_progress"),
      event({ seq: 3, turnId: "t1", event: { type: "plan_updated", entries: [{ content: "Fix", status: "completed" }] } }),
      command(4, "completed", false),
      event({ seq: 5, turnId: "t1", event: { type: "agent_message_chunk", text: "Done." } }),
    ];
    const replayed = mergeSessionEvents([...live].reverse(), []);
    expect(project(replayed).segments).toEqual(project(live).segments);
  });
});
