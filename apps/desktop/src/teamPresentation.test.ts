import { describe, expect, it } from "vitest";

import type { DurableSession } from "./generated/DurableSession";
import type { SessionTeam } from "./generated/SessionTeam";
import type { TeamHead } from "./generated/TeamHead";
import {
  DEFAULT_TEAM, MAX_MEMBERS, activeHeads, addMember, canLead, currentRound, headElapsed, leadOf, memberNames, mergeSentences, parseHeadReports, removeMember, splitTeamNote,
  teamChangeEffects, teamSettingsProblem, updateMember,
} from "./teamPresentation";

function head(sessionId: string, status: TeamHead["status"], live = false): TeamHead {
  return { handle: `h-${sessionId}`, sessionId, agent: "codex", title: sessionId, status, startedAtUnixMs: 1, live };
}

function saved(sessionId: string, lead?: string): DurableSession {
  return {
    sessionId, workspaceRoot: "root", workspacePath: "/work", agent: "codex", agentVersion: "1", transport: "native",
    title: sessionId, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 1,
    ...(lead ? { teamLead: { leadSessionId: lead, handle: "h1" } } : {}),
  };
}

function team(heads: TeamHead[]): SessionTeam {
  return { leadSessionId: "lead", settings: { enabled: true, members: [{ agent: "codex" }], minutesPerHead: 30, worktrees: false }, leadRoute: "tool", heads };
}

describe("team presentation", () => {
  it("offers leading only to the Agents the service names", () => {
    expect(canLead("claude", ["claude", "codex"])).toBe(true);
    expect(canLead("muse", ["claude", "codex"])).toBe(false);
    // An older service names none.
    expect(canLead("claude", [])).toBe(false);
    expect(canLead(undefined, ["claude"])).toBe(false);
  });

  it("folds the team note the service appends away from the user's words", () => {
    // As agentd's block lead sends it (crates/agentd/src/team/blocks.rs).
    expect(splitTeamNote("Fix the parser.\n\n---\nSynchord team: you may hand self-contained parts…")).toEqual({
      words: "Fix the parser.",
      note: "Synchord team: you may hand self-contained parts…",
    });
    expect(splitTeamNote("A line\n\n---\nof my own")).toEqual({ words: "A line\n\n---\nof my own" });
    expect(splitTeamNote("")).toEqual({ words: "" });
  });

  it("counts starting and running heads as active", () => {
    const heads = [head("a", "starting"), head("b", "running"), head("c", "completed"), head("d", "interrupted")];
    expect(activeHeads(team(heads)).map((entry) => entry.sessionId)).toEqual(["a", "b"]);
    expect(activeHeads(undefined)).toEqual([]);
  });

  it("adds and removes members and says what the service would refuse", () => {
    const withCodex = addMember({ ...DEFAULT_TEAM, enabled: true }, "codex");
    expect(withCodex.members).toEqual([{ agent: "codex" }]);
    expect(removeMember(withCodex, 0).members).toEqual([]);
    expect(teamSettingsProblem(withCodex)).toBeUndefined();
    expect(teamSettingsProblem({ ...withCodex, members: [] })).toBe("no_members");
    let full = withCodex;
    for (let index = 0; index < MAX_MEMBERS + 2; index += 1) full = addMember(full, "muse");
    expect(full.members).toHaveLength(MAX_MEMBERS);
    expect(teamSettingsProblem({ ...withCodex, members: Array(MAX_MEMBERS + 1).fill({ agent: "muse" }) })).toBe("cap");
    expect(teamSettingsProblem({ ...withCodex, minutesPerHead: 0 })).toBe("budget");
    // Off, no member needs adding yet.
    expect(teamSettingsProblem(DEFAULT_TEAM)).toBeUndefined();
  });

  it("tells which heads are live and whether one is not listed yet", () => {
    const change = team([head("a", "running", true), head("b", "completed")]);
    expect(teamChangeEffects(change, [saved("a"), saved("b")])).toEqual({ live: ["a"], closed: ["b"], unlisted: false });
    expect(teamChangeEffects(change, [saved("a")]).unlisted).toBe(true);
  });

  it("finds a head's lead among the listed conversations", () => {
    const sessions = [saved("lead"), saved("h", "lead"), saved("orphan", "gone")];
    expect(leadOf(sessions[1], sessions)?.sessionId).toBe("lead");
    expect(leadOf(sessions[0], sessions)).toBeUndefined();
    expect(leadOf(sessions[2], sessions)).toBeUndefined();
  });
});

describe("head reports", () => {
  const prompt = [
    "Reports from your heads, sent by Synchord:",
    "",
    "## h1 · Muse Code · Implement is_prime and tests — completed",
    "",
    "Merged into your checkout: src/numbers.py, tests/test_numbers.py.",
    "",
    "Done. No commits made.",
    "- one file",
    "",
    "## h2 · Codex · Docs — stopped (Stopped by the leader.)",
    "",
    "(The head gave no final reply.)",
    "",
    "Not started:",
    "- muse \"Docs\": The user has not allowed Muse Code",
    "",
    "Build on these reports rather than redoing them. Then answer the user.",
  ].join("\n");

  it("reads each head's part back, without the lead's closing instruction", () => {
    const { heads, notStarted } = parseHeadReports(prompt);
    expect(heads).toEqual([
      { handle: "h1", agent: "Muse Code", title: "Implement is_prime and tests", status: "completed", merged: "Merged into your checkout: src/numbers.py, tests/test_numbers.py.", report: "Done. No commits made.\n- one file" },
      { handle: "h2", agent: "Codex", title: "Docs", status: "stopped", detail: "Stopped by the leader.", report: "(The head gave no final reply.)" },
    ]);
    expect(notStarted).toEqual(["muse \"Docs\": The user has not allowed Muse Code"]);
  });

  it("reads a merge line by any of its sentences, and splits it into them", () => {
    const report = ["Reports from your heads, sent by Synchord:", "", "## h1 · Codex · Vendor — completed", "", "Not merged into your checkout: vendor/tool.", "",
      "Cloned the tool.", "", "Build on these reports rather than redoing them. Then answer the user."].join("\n");
    expect(parseHeadReports(report).heads[0]).toMatchObject({ merged: "Not merged into your checkout: vendor/tool.", report: "Cloned the tool." });
    expect(mergeSentences("Merged into your checkout: a.rs, b.rs. Conflicts to resolve in: b.rs. Not merged into your checkout: vendor/tool."))
      .toEqual(["Merged into your checkout: a.rs, b.rs.", "Conflicts to resolve in: b.rs.", "Not merged into your checkout: vendor/tool."]);
    expect(mergeSentences("Its worktree had no changes to merge.")).toEqual(["Its worktree had no changes to merge."]);
  });

  it("reads nothing from text that is not in the reports' shape", () => {
    expect(parseHeadReports("Reports from your heads, sent by Synchord:\n\nfree text")).toEqual({ heads: [], notStarted: [] });
  });

  it("counts a finished head's time up to its end, and a running one's up to now", () => {
    expect(headElapsed({ startedAtUnixMs: 1_000, finishedAtUnixMs: 61_000 }, 500_000)).toBe(60_000);
    expect(headElapsed({ startedAtUnixMs: 1_000 }, 31_000)).toBe(30_000);
  });
});

describe("members and rounds", () => {
  it("names members as the service does, and changes one at a time", () => {
    const settings = { ...DEFAULT_TEAM, members: [{ agent: "muse" as const, model: "spark", reasoningEffort: "high" }, { agent: "codex" as const }, { agent: "muse" as const }] };
    expect(memberNames(settings.members)).toEqual(["muse-1", "codex-1", "muse-2"]);
    // Each member on its own: the other muse keeps its defaults.
    const light = updateMember(settings, 2, { model: "spark-mini" });
    expect(light.members[2]).toEqual({ agent: "muse", model: "spark-mini" });
    expect(light.members[0]).toEqual(settings.members[0]);
    // A new model drops the effort; the default model is no entry.
    expect(updateMember(settings, 0, { model: "other" }).members[0]).toEqual({ agent: "muse", model: "other" });
    expect(updateMember(settings, 0, { model: "" }).members[0]).toEqual({ agent: "muse" });
    // Another Agent starts on its defaults.
    expect(updateMember(settings, 0, { agent: "codex" }).members[0]).toEqual({ agent: "codex" });
    // A permission mode is the member's own; blank is the Agent's default,
    // and another Agent has other modes.
    const asking = updateMember(settings, 1, { permissionMode: "read-only" });
    expect(asking.members[1]).toEqual({ agent: "codex", permissionMode: "read-only" });
    expect(updateMember(asking, 1, { model: "gpt" }).members[1]).toEqual({ agent: "codex", model: "gpt", permissionMode: "read-only" });
    expect(updateMember(asking, 1, { permissionMode: "" }).members[1]).toEqual({ agent: "codex" });
    expect(updateMember(asking, 1, { agent: "muse" }).members[1]).toEqual({ agent: "muse" });
  });

  it("holds the latest round: heads started after every earlier head had finished", () => {
    const at = (sessionId: string, start: number, end: number | undefined, status: TeamHead["status"]): TeamHead =>
      ({ ...head(sessionId, status), startedAtUnixMs: start, ...(end === undefined ? {} : { finishedAtUnixMs: end }) });
    const first = [at("a", 10, 50, "completed"), at("b", 12, 60, "completed")];
    const second = [at("c", 100, 150, "completed"), at("d", 105, undefined, "running")];
    expect(currentRound([...first, ...second]).map((item) => item.sessionId)).toEqual(["c", "d"]);
    // A head that started while another still worked belongs to its round.
    expect(currentRound([at("a", 10, 50, "completed"), at("b", 40, 90, "completed")]).map((item) => item.sessionId)).toEqual(["a", "b"]);
    expect(currentRound([])).toEqual([]);
  });
});
