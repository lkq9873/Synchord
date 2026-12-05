// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DurableSession } from "./generated/DurableSession";
import type { Review } from "./generated/Review";
import type { ReviewStatus } from "./generated/ReviewStatus";
import { ReviewLinks, ReviewPanel } from "./ReviewPanel";

afterEach(cleanup);

const fresh = vi.fn(async () => ({ round: 1, freshness: "current" as const, current: { repository: true }, changed: [], changedOmitted: 0 }));

const saved = (sessionId: string, agent: DurableSession["agent"], title: string): DurableSession => ({
  sessionId, workspaceRoot: "root", workspacePath: "/work", agent, agentVersion: "1", transport: "native", title, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 1,
});
const sessions = [saved("work", "codex", "Parser work"), saved("rev", "claude", "Review: Parser work")];
const names = { codex: "Codex", claude: "Claude Code", grok: "Grok Build", muse: "Muse Code", antigravity: "Antigravity" } as const;
const agentName = (agent: keyof typeof names) => names[agent];

function review(status: ReviewStatus): Review {
  return {
    reviewId: "r1", implementerSessionId: "work", implementerAgent: "codex", reviewerSessionId: "rev", reviewerAgent: "claude", workspacePath: "/work", createdAtUnixMs: 1,
    rounds: [{
      round: 1, status, brief: "Check two().", requestedAtUnixMs: 1, requestTurnId: "t1",
      evidence: { revision: { repository: true, branch: "main", head: "abcdef0123", tree: "t", workspaceTree: "t" }, base: "abcdef0123", files: [{ path: "src/lib.rs", status: "M", added: 1, removed: 0 }], filesOmitted: 0, diffBytes: 10, diffOmittedBytes: 0, checks: [{ command: "cargo test", outcome: "passed", exitCode: 0 }], turns: 1 },
    }],
  };
}

describe("the Reviews view", () => {
  it("shows the implementer its reviewer, the round's evidence, Stop while it works, and Open", async () => {
    const onOpen = vi.fn();
    const onStop = vi.fn(async () => undefined);
    render(<ReviewPanel agentName={agentName} connected loadFreshness={fresh} onNextRound={vi.fn()} onReturn={vi.fn()} loadFindings={vi.fn()} onOpen={onOpen} onStop={onStop} reviews={[review("reviewing")]} sessionId="work" sessions={sessions} />);
    const card = screen.getByText("Review: Parser work").closest("li")!;
    expect(within(card).getByText("Review: Parser work")).toBeTruthy();
    expect(within(card).getByText("Claude Code · Round 1 · Reviewing")).toBeTruthy();
    expect(within(card).getByText("main at abcdef01, with uncommitted work")).toBeTruthy();
    // Findings are not offered before the reviewer finished.
    expect(within(card).queryByText("Findings")).toBeNull();
    fireEvent.click(within(card).getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(onStop).toHaveBeenCalledExactlyOnceWith("r1"));
    fireEvent.click(within(card).getByRole("button", { name: "Open" }));
    expect(onOpen).toHaveBeenCalledExactlyOnceWith("rev");
  });

  it("reads a finished round's findings when they are unfolded", async () => {
    const loadFindings = vi.fn(async () => ({ round: 1, findings: "src/lib.rs:2 two() never returns." }));
    render(<ReviewPanel agentName={agentName} connected loadFreshness={fresh} onNextRound={vi.fn()} onReturn={vi.fn()} loadFindings={loadFindings} onOpen={vi.fn()} onStop={vi.fn()} reviews={[review("findings_ready")]} sessionId="rev" sessions={sessions} />);
    // Seen from the reviewer: the work it reviews, and no Stop.
    expect(screen.getByText("Reviewed by this conversation")).toBeTruthy();
    expect(screen.getByText("Parser work")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
    expect(loadFindings).not.toHaveBeenCalled();
    const findings = screen.getByText("Findings").closest("details")!;
    findings.open = true;
    fireEvent(findings, new Event("toggle"));
    await waitFor(() => expect(screen.getByText("src/lib.rs:2 two() never returns.")).toBeTruthy());
    expect(loadFindings).toHaveBeenCalledExactlyOnceWith("r1", 1);
  });

  it("gives finished findings back to the implementer with the user's note, once", async () => {
    const onReturn = vi.fn(async () => undefined);
    const ready = review("findings_ready");
    const view = render(<ReviewPanel agentName={agentName} connected loadFreshness={fresh} onNextRound={vi.fn()} loadFindings={vi.fn()} onOpen={vi.fn()} onReturn={onReturn} onStop={vi.fn()} reviews={[ready]} sessionId="work" sessions={sessions} />);
    fireEvent.change(screen.getByLabelText("Note for the implementer (optional)"), { target: { value: "  Fix the first one only.  " } });
    fireEvent.click(screen.getByRole("button", { name: "Return to “Parser work”" }));
    await waitFor(() => expect(onReturn).toHaveBeenCalledExactlyOnceWith(ready, 1, "Fix the first one only.", false));
    // Returned: said so, and nothing more to return.
    const returned = { ...ready, rounds: [{ ...ready.rounds[0], status: "returned" as const, returnedTurnId: "back" }] };
    view.rerender(<ReviewPanel agentName={agentName} connected loadFreshness={fresh} onNextRound={vi.fn()} loadFindings={vi.fn()} onOpen={vi.fn()} onReturn={onReturn} onStop={vi.fn()} reviews={[returned]} sessionId="work" sessions={sessions} />);
    expect(screen.getByText("Returned to the implementer")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Return to/ })).toBeNull();
  });

  it("keeps the note and says why when the findings could not go back", async () => {
    const onReturn = vi.fn(async () => { throw new Error("remote RPC error -32001: The implementer's conversation is not running; open it first."); });
    render(<ReviewPanel agentName={agentName} connected loadFreshness={fresh} onNextRound={vi.fn()} loadFindings={vi.fn()} onOpen={vi.fn()} onReturn={onReturn} onStop={vi.fn()} reviews={[review("findings_ready")]} sessionId="rev" sessions={sessions} />);
    fireEvent.change(screen.getByLabelText("Note for the implementer (optional)"), { target: { value: "Keep me" } });
    fireEvent.click(screen.getByRole("button", { name: "Return to “Parser work”" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe("The findings were not returned: The implementer's conversation is not running; open it first."));
    expect((screen.getByLabelText("Note for the implementer (optional)") as HTMLTextAreaElement).value).toBe("Keep me");
  });

  it("warns when the work has left the reviewed revision, and returns only marked stale", async () => {
    const onReturn = vi.fn(async () => undefined);
    const stale = vi.fn(async () => ({ round: 1, freshness: "stale" as const, current: { repository: true }, changed: [{ path: "src/extra.rs", status: "A", added: 1, removed: 0 }], changedOmitted: 0 }));
    const ready = review("findings_ready");
    render(<ReviewPanel agentName={agentName} connected loadFindings={vi.fn()} loadFreshness={stale} onNextRound={vi.fn()} onOpen={vi.fn()} onReturn={onReturn} onStop={vi.fn()} reviews={[ready]} sessionId="work" sessions={sessions} />);
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("The work has changed since this review: src/extra.rs."));
    expect(stale).toHaveBeenCalledExactlyOnceWith("r1");
    fireEvent.click(screen.getByRole("button", { name: "Return to “Parser work”, marked stale" }));
    await waitFor(() => expect(onReturn).toHaveBeenCalledExactlyOnceWith(ready, 1, "", true));
  });

  it("checks again when a return is refused for a stale review", async () => {
    let freshness: "current" | "stale" = "current";
    const load = vi.fn(async () => ({ round: 1, freshness, current: { repository: true }, changed: [], changedOmitted: 0 }));
    const onReturn = vi.fn(async () => { freshness = "stale"; throw new Error("remote RPC error -32042: The work has changed since this review."); });
    render(<ReviewPanel agentName={agentName} connected loadFindings={vi.fn()} loadFreshness={load} onNextRound={vi.fn()} onOpen={vi.fn()} onReturn={onReturn} onStop={vi.fn()} reviews={[review("findings_ready")]} sessionId="work" sessions={sessions} />);
    await waitFor(() => expect(load).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Return to “Parser work”" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Return to “Parser work”, marked stale" })).toBeTruthy());
    expect(load).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("offers another round once the latest has finished", () => {
    const onNextRound = vi.fn();
    const returned = { ...review("returned"), rounds: [{ ...review("returned").rounds[0], returnedTurnId: "back" }] };
    const view = render(<ReviewPanel agentName={agentName} connected loadFindings={vi.fn()} loadFreshness={fresh} onNextRound={onNextRound} onOpen={vi.fn()} onReturn={vi.fn()} onStop={vi.fn()} reviews={[returned]} sessionId="work" sessions={sessions} />);
    fireEvent.click(screen.getByRole("button", { name: "Ask for another round" }));
    expect(onNextRound).toHaveBeenCalledExactlyOnceWith(returned);
    view.rerender(<ReviewPanel agentName={agentName} connected loadFindings={vi.fn()} loadFreshness={fresh} onNextRound={onNextRound} onOpen={vi.fn()} onReturn={vi.fn()} onStop={vi.fn()} reviews={[review("reviewing")]} sessionId="work" sessions={sessions} />);
    expect(screen.queryByRole("button", { name: "Ask for another round" })).toBeNull();
  });

  it("says when there is nothing, and when the other side was deleted", () => {
    const view = render(<ReviewPanel agentName={agentName} connected loadFreshness={fresh} onNextRound={vi.fn()} onReturn={vi.fn()} loadFindings={vi.fn()} onOpen={vi.fn()} onStop={vi.fn()} reviews={[]} sessionId="work" sessions={sessions} />);
    expect(screen.getByText(/No reviews yet/)).toBeTruthy();
    view.rerender(<ReviewPanel agentName={agentName} connected loadFreshness={fresh} onNextRound={vi.fn()} onReturn={vi.fn()} loadFindings={vi.fn()} onOpen={vi.fn()} onStop={vi.fn()} reviews={[review("findings_ready")]} sessionId="work" sessions={[sessions[0]]} />);
    expect(screen.getByText("Its conversation was deleted.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Open" })).toBeNull();
  });
});

describe("the header's links between the two conversations", () => {
  it("takes a reviewer to the work it reviews, and an implementer to its reviews", () => {
    const onOpen = vi.fn();
    const onShowReviews = vi.fn();
    const view = render(<ReviewLinks agentName={agentName} onOpen={onOpen} onShowReviews={onShowReviews} reviews={[review("findings_ready")]} sessionId="rev" sessions={sessions} />);
    fireEvent.click(screen.getByRole("button", { name: "Reviews “Parser work”" }));
    expect(onOpen).toHaveBeenCalledExactlyOnceWith("work");
    view.rerender(<ReviewLinks agentName={agentName} onOpen={onOpen} onShowReviews={onShowReviews} reviews={[review("findings_ready")]} sessionId="work" sessions={sessions} />);
    fireEvent.click(screen.getByRole("button", { name: "Claude Code · Findings ready" }));
    expect(onShowReviews).toHaveBeenCalledOnce();
    view.rerender(<ReviewLinks agentName={agentName} onOpen={onOpen} onShowReviews={onShowReviews} reviews={[review("findings_ready")]} sessionId="elsewhere" sessions={sessions} />);
    expect(screen.queryByRole("button")).toBeNull();
  });
});
