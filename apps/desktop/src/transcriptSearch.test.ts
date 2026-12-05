import { describe, expect, it } from "vitest";

import { findInTranscript, transcriptLines } from "./transcriptSearch";
import type { SessionEvent } from "./generated/SessionEvent";

const at = (seq: number, turnId: string | undefined, event: Record<string, unknown>): SessionEvent =>
  ({ sessionId: "s", seq, turnId, event }) as unknown as SessionEvent;

const said = (seq: number, turnId: string, prompt: string) =>
  at(seq, turnId, { type: "turn_started", prompt, attachments: [] });
const answered = (seq: number, turnId: string, text: string) =>
  at(seq, turnId, { type: "agent_message_chunk", text });

describe("what a transcript search can see", () => {
  /**
   * Only what a person said and what an Agent answered. Tool titles, command
   * output and protocol errors repeat across every session, and a search that
   * matches them buries the sentence someone was looking for.
   */
  it("reads prompts and answers, and nothing else", () => {
    const events = [
      said(1, "t1", "今天天气咋样"),
      at(2, "t1", { type: "tool_call", toolCallId: "x", title: "天气 API", status: "completed" }),
      at(3, "t1", { type: "command_output", text: "天气 command output" }),
      at(4, "t1", { type: "protocol_error", message: "天气 failed" }),
      answered(5, "t1", "你想查哪个城市"),
    ];
    expect(transcriptLines(events).map((line) => line.text)).toEqual([
      "今天天气咋样",
      "你想查哪个城市",
    ]);
  });

  /**
   * An Agent's answer arrives in fragments and the split is arbitrary. Search
   * the chunks separately and a needle landing on a boundary is invisible --
   * and nobody would ever find out why.
   */
  it("finds no words of the user's in a turn the Agent began itself", () => {
    const events = [
      at(1, "t1", { type: "turn_started", prompt: "", attachments: [], origin: { type: "background_task", summary: "Build finished" } }),
      answered(2, "t1", "The build passed"),
    ];
    expect(transcriptLines(events).map((line) => [line.speaker, line.text])).toEqual([["agent", "The build passed"]]);
  });

  it("searches the user's words, not the team note Synchord added to them", () => {
    const events = [said(1, "t1", "Split the parser work\n\n---\nSynchord team: you may hand self-contained parts")];
    expect(transcriptLines(events).map((line) => line.text)).toEqual(["Split the parser work"]);
    expect(findInTranscript(events, "self-contained")).toHaveLength(0);
  });

  it("joins the chunks of one answer before searching them", () => {
    const events = [said(1, "t1", "问题"), answered(2, "t1", "告诉我城"), answered(3, "t1", "市名就行")];
    expect(transcriptLines(events).map((line) => line.text)).toEqual(["问题", "告诉我城市名就行"]);
    expect(findInTranscript(events, "城市名")).toHaveLength(1);
  });

  it("keeps two turns apart even when the same speaker runs on", () => {
    const events = [said(1, "t1", "一"), answered(2, "t1", "甲"), said(3, "t2", "二"), answered(4, "t2", "乙")];
    expect(transcriptLines(events)).toHaveLength(4);
  });
});

describe("finding a line again", () => {
  const events = [
    said(1, "t1", "帮我看看事件日志"),
    answered(2, "t1", "事件日志在 event_journal.rs，压缩后的事件会折进快照文件里。"),
    said(3, "t2", "那快照呢"),
    answered(4, "t2", "快照只存 turnId 和状态。"),
  ];

  it("returns nothing for an empty query rather than everything", () => {
    expect(findInTranscript(events, "")).toEqual([]);
    expect(findInTranscript(events, "   ")).toEqual([]);
  });

  it("finds what an Agent said, which the old search could not", () => {
    const matches = findInTranscript(events, "event_journal");
    expect(matches).toHaveLength(1);
    expect(matches[0].speaker).toBe("agent");
    expect(matches[0].turnId).toBe("t1");
    expect(matches[0].snippet).toContain("event_journal.rs");
  });

  it("says which turn each hit belongs to, so a result can be opened at it", () => {
    const matches = findInTranscript(events, "快照");
    expect(matches.map((match) => match.turnId)).toEqual(["t1", "t2", "t2"]);
  });

  it("marks where the needle sits inside the snippet", () => {
    const [match] = findInTranscript(events, "事件日志");
    expect(match.snippet.slice(match.offset, match.offset + match.length)).toBe("事件日志");
  });

  it("is case-insensitive without changing what it shows", () => {
    const [match] = findInTranscript(events, "EVENT_JOURNAL");
    expect(match.snippet).toContain("event_journal.rs");
  });

  it("stops at the limit rather than returning a whole transcript", () => {
    const many = Array.from({ length: 50 }, (_, index) => answered(index + 1, "t1", "重复 "));
    expect(findInTranscript(many, "重复", 5)).toHaveLength(5);
  });
});
