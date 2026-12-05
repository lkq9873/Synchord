import { describe, expect, it } from "vitest";

import type { TeamHead } from "./generated/TeamHead";
import { hydraEntries, membersForParts, partTitle } from "./hydraParts";

function head(sessionId: string, title: string, member: string, startedAtUnixMs = 1): TeamHead {
  return { handle: `h${sessionId}`, sessionId, agent: member.startsWith("muse") ? "muse" : "codex", title, member, status: "running", startedAtUnixMs, live: true, leadTurnId: "t" };
}

describe("a hydra block's parts", () => {
  it("counts each part once it is whole, as the service does while the reply streams", () => {
    const partial = hydraEntries("[{\"member\": \"codex-1\", \"title\": \"Parser\", \"brief\": \"Fix {the} [parser], \\\"now\\\".\"},\n {\"member\": \"codex-2\", \"brief\": \"Wr");
    expect(partial).toEqual({ holdsEntries: true, unfinished: true, entries: [{ member: "codex-1", title: "Parser", brief: "Fix {the} [parser], \"now\"." }] });
    const whole = hydraEntries("[{\"member\": \"codex-1\", \"brief\": \"a\"}, {\"agent\": \"Muse Code\", \"task\": \"Docs\", \"prompt\": \"Write.\"}]");
    expect(whole.unfinished).toBe(false);
    expect(whole.entries).toEqual([{ member: "codex-1", brief: "a" }, { agent: "Muse Code", title: "Docs", brief: "Write." }]);
    expect(hydraEntries("{\"agent\": \"codex\", \"brief\": \"Look.\"}").entries).toEqual([{ agent: "codex", brief: "Look." }]);
    expect(hydraEntries("  ").entries).toEqual([]);
  });

  it("marks what cannot start, and says when a block holds no parts", () => {
    expect(hydraEntries("[{\"brief\": \"a\"}, \"text\", {\"brief\": x}]").entries).toEqual([{ brief: "a" }, { invalid: true }, { invalid: true }]);
    expect(hydraEntries("not json").holdsEntries).toBe(false);
  });

  it("titles a part as the service titles its member's conversation", () => {
    expect(partTitle({ title: "  Fix   the parser " })).toBe("Fix the parser");
    expect(partTitle({ brief: "First line\nsecond" })).toBe("First line");
    const long = partTitle({ title: "word ".repeat(40) });
    expect([...long]).toHaveLength(80);
    expect(long.endsWith("…")).toBe(true);
  });

  it("finds the member that took each part, once each, by its title and member or Agent", () => {
    const heads = [head("2", "Docs", "muse-1", 2), head("1", "Parser", "codex-1", 1), head("3", "Parser", "codex-2", 3)];
    const parts = [{ member: "codex-1", title: "Parser" }, { agent: "Muse Code", title: "Docs" }, { agent: "codex", title: "Parser" }, { member: "codex-3", title: "Parser" }, { invalid: true as const }];
    expect(membersForParts(parts, heads).map((taken) => taken?.sessionId)).toEqual(["1", "2", "3", undefined, undefined]);
  });
});
