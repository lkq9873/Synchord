// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ListPullRequestsResponse } from "./generated/ListPullRequestsResponse";
import type { PullRequestDetail } from "./generated/PullRequestDetail";
import type { PullRequestSummary } from "./generated/PullRequestSummary";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call }));
import { LocaleProvider } from "./locale";
import { PullRequestDetailView, PullRequestList } from "./PullRequests";

beforeEach(() => { vi.clearAllMocks(); });
afterEach(cleanup);

// Synchord's own #1, its title, branch, head and size as GitHub has them;
// the check and the review thread are the pictures' (the repository has no CI).
const HEAD = "f32b20b7739e8c61e3bea9c3053033bc9cd9d557";
const summary = (extra: Partial<PullRequestSummary> = {}): PullRequestSummary => ({
  number: 1, title: "Free turn slot atomically with end journaling", state: "open", isDraft: false, url: "https://github.com/lkq9873/Synchord/pull/1",
  authorLogin: "lkq9873", baseRefName: "main", headRefName: "claude/admiring-cori-6368vn", headRefOid: HEAD, createdAt: "2026-09-24T14:30:04Z", updatedAt: "2026-09-24T16:01:32Z",
  additions: 444, deletions: 26, changedFiles: 9, reviewDecision: "review_required", requestedReviewers: [], isMine: true, reviewRequestedFromMe: false, matchesCurrentBranch: true, ...extra,
});
const listing = (extra: Partial<ListPullRequestsResponse> = {}): ListPullRequestsResponse => ({
  repository: "/home/person/Synchord", remote: "origin", repoSlug: "lkq9873/Synchord", localBranch: "claude/admiring-cori-6368vn", localHeadOid: HEAD,
  available: true, ghAvailable: true, ghAuthenticated: true, viewerLogin: "lkq9873", currentBranchPullRequest: 1,
  pullRequests: [
    summary(),
    summary({ number: 3, title: "Record Grok Build's per-prompt tokens for a scheduled run", headRefName: "grok", isMine: false, matchesCurrentBranch: false, reviewRequestedFromMe: true, additions: 350, deletions: 7, changedFiles: 4 }),
    summary({ number: 2, title: "agentd: connect Antigravity server session.context and session.compact", headRefName: "antigravity", isMine: false, matchesCurrentBranch: false, isDraft: true, reviewDecision: "none" }),
  ],
  truncated: false, ...extra,
});
const detail = (): PullRequestDetail => ({
  identity: { repository: "/home/person/Synchord", remote: "origin", repoSlug: "lkq9873/Synchord", number: 1, url: summary().url, baseRefName: "main", headRefName: "claude/admiring-cori-6368vn", headRefOid: HEAD, updatedAt: summary().updatedAt },
  freshness: { headRefOid: HEAD, updatedAt: summary().updatedAt, baseRefName: "main", headRefName: "claude/admiring-cori-6368vn", localBranch: "claude/admiring-cori-6368vn", localHeadOid: HEAD, headMatchesLocal: true },
  title: summary().title, body: "## Summary\n\nA turn started the moment the previous one ended could be refused.", bodyTruncated: false, state: "open", isDraft: false, authorLogin: "lkq9873",
  createdAt: summary().createdAt, updatedAt: summary().updatedAt, reviewDecision: "review_required", requestedReviewers: [], isMine: true, reviewRequestedFromMe: false,
  additions: 444, deletions: 26, changedFiles: 9, files: [{ path: "crates/agentd/src/session.rs", additions: 4, deletions: 4 }], filesTruncated: false,
  comments: [], commentsTruncated: false, reviews: [], reviewsTruncated: false,
  reviewThreads: [{ id: "t1", path: "crates/agentd/src/session.rs", side: "right", line: 412, outdated: false, diffHunk: "@@ -405,7 +405,7 @@\n+ let _slot = self.current_turn.lock().await;", diffHunkTruncated: false,
    comments: [{ id: "c1", authorLogin: "lkq9873", body: "The cancel path should take the slot first too.", bodyTruncated: false, createdAt: "2026-09-24T14:35:00Z" }], commentsTruncated: false }],
  reviewThreadsTruncated: false,
  checksSummary: { total: 2, passed: 1, failed: 1, pending: 0, skipped: 0 },
  checks: [
    { id: "k1", name: "Rust (Linux)", kind: "check_run", status: "failed", rawStatus: "COMPLETED", conclusion: "FAILURE", canReadFailureLog: true, failureLogTail: "assertion failed: started.is_ok()", failureLogTruncated: false },
    { id: "k2", name: "Frontend", kind: "check_run", status: "passed", rawStatus: "COMPLETED", conclusion: "SUCCESS", canReadFailureLog: false, failureLogTruncated: false },
  ],
  checksTruncated: false,
} as PullRequestDetail);

it("lists the open pull requests by whose they are, and says why none can be read", async () => {
  const onOpen = vi.fn();
  api.call.mockResolvedValue(listing());
  render(<PullRequestList onOpen={onOpen} sessionId="s1" />);
  await screen.findByText("lkq9873/Synchord");
  expect(api.call).toHaveBeenCalledWith("git.pr.list", { sessionId: "s1" });
  const headings = screen.getAllByRole("heading", { level: 4 }).map((node) => node.textContent);
  expect(headings).toEqual(["This branch's", "Asking for your review", "Others"]);
  expect(screen.getByText("#1 · claude/admiring-cori-6368vn → main · 9 files +444 −26")).toBeTruthy();
  expect(screen.getByText("Draft")).toBeTruthy();
  fireEvent.click(screen.getByText("Record Grok Build's per-prompt tokens for a scheduled run"));
  expect(onOpen).toHaveBeenCalledWith(3);
  cleanup();

  api.call.mockResolvedValue(listing({ ghAuthenticated: false, available: false, pullRequests: [] }));
  render(<LocaleProvider locale="zh-Hans"><PullRequestList onOpen={onOpen} sessionId="s1" /></LocaleProvider>);
  expect((await screen.findByRole("status")).textContent).toBe("gh 还没登录：在终端里运行 gh auth login，再重新读取。");
  cleanup();

  // A repository with no remote is answered before gh is asked: gh is not "missing".
  api.call.mockResolvedValue(listing({ available: false, ghAvailable: false, ghAuthenticated: false, unavailableReason: "no_remote", unavailableDetail: "No Git remote is configured for this repository", pullRequests: [] }));
  render(<LocaleProvider locale="zh-Hans"><PullRequestList onOpen={onOpen} sessionId="s1" /></LocaleProvider>);
  expect((await screen.findByRole("status")).textContent).toBe("这个仓库没有 GitHub 上的远端。");
});

it("gives the chosen failed check and review thread to this conversation, worded as the service words it", async () => {
  const onSent = vi.fn();
  api.call.mockImplementation(async (method: string) => {
    if (method === "git.pr.get") return { repository: "/home/person/Synchord", remote: "origin", pullRequest: detail() };
    if (method === "git.pr.previewFix") return { repository: "/home/person/Synchord", remote: "origin", number: 1, headRefOid: HEAD, updatedAt: "", sessionId: "s1", prompt: "Address feedback on GitHub Pull Request #1: Free turn slot atomically with end journaling" };
    if (method === "git.pr.sendFix") return { repository: "/home/person/Synchord", remote: "origin", number: 1, headRefOid: HEAD, updatedAt: "", sessionId: "s1", turnId: "turn-9", prompt: "…" };
    return {};
  });
  render(<PullRequestDetailView agentName="Claude Code" backLabel="Pull requests" conversationTitle="Free turn slot" number={1} onBack={() => undefined} onSent={onSent} renderMarkdown={(text) => <p>{text}</p>} sessionId="s1" />);
  await screen.findByText("GitHub's head is f32b20b, as this branch is here");
  expect(screen.getByText("Checks · 1 of 2 failed")).toBeTruthy();
  expect(screen.getByText("assertion failed: started.is_ok()")).toBeTruthy();
  expect(screen.getByText("crates/agentd/src/session.rs:412")).toBeTruthy();
  const fix = screen.getByRole("button", { name: "Give to this conversation" }) as HTMLButtonElement;
  expect(fix.disabled).toBe(true);
  for (const box of screen.getAllByRole("checkbox", { name: "Give to an Agent" })) fireEvent.click(box);
  fireEvent.click(screen.getByRole("button", { name: "Give to this conversation · 2" }));

  const dialog = await screen.findByRole("dialog", { name: "Give these 2 to Claude Code to fix?" });
  expect(within(dialog).getByText("Check Rust (Linux) failed")).toBeTruthy();
  expect(within(dialog).getByText("Review thread · crates/agentd/src/session.rs:412")).toBeTruthy();
  await within(dialog).findByText(/Address feedback on GitHub Pull Request #1/);
  expect(api.call).toHaveBeenCalledWith("git.pr.previewFix", { sessionId: "s1", number: 1, expectedHeadRefOid: HEAD, threadIds: ["t1"], reviewIds: [], commentIds: [], failedCheckIds: ["k1"], includeAllUnresolvedFeedback: false, prompt: undefined });
  fireEvent.click(within(dialog).getByRole("button", { name: "Send to this conversation" }));
  await waitFor(() => expect(onSent).toHaveBeenCalled());
  expect(api.call).toHaveBeenCalledWith("git.pr.sendFix", expect.objectContaining({ threadIds: ["t1"], failedCheckIds: ["k1"], expectedHeadRefOid: HEAD }));
  expect(screen.getByText("Sent to this conversation.")).toBeTruthy();
});

it("asks a reason before requesting changes, merges only at the head it showed, and reads again when that head moved", async () => {
  let reads = 0;
  api.call.mockImplementation(async (method: string) => {
    if (method === "git.pr.get") { reads += 1; return { repository: "/home/person/Synchord", remote: "origin", pullRequest: detail() }; }
    if (method === "git.pr.review") return { repository: "", remote: "origin", number: 1, headRefOid: HEAD, event: "request_changes", summary: "Requested changes on #1." };
    if (method === "git.pr.merge") throw new Error("remote RPC error -32043: pull request head changed; refresh before merging");
    return {};
  });
  render(<PullRequestDetailView agentName="Claude Code" backLabel="Pull requests" conversationTitle="Free turn slot" number={1} onBack={() => undefined} onSent={() => undefined} renderMarkdown={(text) => <p>{text}</p>} sessionId="s1" viewerLogin="lkq9873" />);
  fireEvent.click(await screen.findByRole("button", { name: "Submit review…" }));
  const review = screen.getByRole("dialog", { name: "Submit a review" });
  fireEvent.click(within(review).getByRole("radio", { name: /Request changes/ }));
  const submit = within(review).getByRole("button", { name: "Submit review" }) as HTMLButtonElement;
  expect(submit.disabled).toBe(true);
  fireEvent.change(within(review).getByRole("textbox"), { target: { value: "Take the slot on the cancel path too." } });
  fireEvent.click(submit);
  await screen.findByText("Requested changes on #1.");
  expect(api.call).toHaveBeenCalledWith("git.pr.review", { sessionId: "s1", number: 1, expectedHeadRefOid: HEAD, confirmed: true, event: "request_changes", body: "Take the slot on the cancel path too." });

  fireEvent.click(screen.getByRole("button", { name: "Merge…" }));
  const merge = screen.getByRole("dialog", { name: "Merge into main?" });
  expect(within(merge).getByText(/Merged only while GitHub's head is still f32b20b/)).toBeTruthy();
  fireEvent.click(within(merge).getByRole("radio", { name: /Squash into one commit/ }));
  const before = reads;
  fireEvent.click(within(merge).getByRole("button", { name: "Merge" }));
  await within(merge).findByRole("alert");
  expect(api.call).toHaveBeenCalledWith("git.pr.merge", { sessionId: "s1", number: 1, expectedHeadRefOid: HEAD, confirmed: true, method: "squash" });
  await waitFor(() => expect(reads).toBeGreaterThan(before));
});
