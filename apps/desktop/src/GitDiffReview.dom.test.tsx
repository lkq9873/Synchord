// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { GitDiffReview } from "./GitDiffReview";
import type { ReadGitDiffResponse } from "./generated/ReadGitDiffResponse";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

afterEach(cleanup);

const diff: ReadGitDiffResponse = {
  path: "review.txt",
  revision: "review-1",
  patch: "@@ -1 +1 @@\n-old\n+new\n",
  truncated: false,
  hunks: [
    { id: "staged-1", layer: "staged", header: "@@ -1 +1 @@", patch: "@@ -1 +1 @@\n-old\n+new\n" },
    { id: "working-1", layer: "unstaged", header: "@@ -3 +3 @@", patch: "@@ -3 +3 @@\n-before\n+after\n" },
  ],
};

// One working-tree hunk taken back against the revision
// reviewed, after a review of exactly that patch, and undone from where it
// was done until the next destructive Git action.
describe("reverting one hunk", () => {
  beforeEach(() => {
    rpc.callAgentd.mockReset();
    rpc.callAgentd.mockImplementation(async (method: string) => method === "git.discardHunk"
      ? { status: { repository: true, revision: "after-revert", changes: [] }, summary: "Discarded one reviewed hunk in review.txt.", undoAvailable: true }
      : { status: { repository: true, revision: "after-undo", changes: [] }, summary: "Restored.", undoAvailable: false });
  });

  it("is offered on a working-tree hunk alone", () => {
    render(<GitDiffReview diff={diff} onError={vi.fn()} onMutated={vi.fn()} sessionId="session-1" />);
    expect(screen.getAllByRole("button", { name: "Review revert" })).toHaveLength(1);
    const working = screen.getByText("Working tree hunk").closest("section")!;
    expect(working.textContent).toContain("Review revert");
  });

  it("reverts the reviewed patch, then undoes it from the state it left", async () => {
    const onMutated = vi.fn();
    render(<GitDiffReview diff={diff} onError={vi.fn()} onMutated={onMutated} sessionId="session-1" />);
    fireEvent.click(screen.getByRole("button", { name: "Review revert" }));
    const dialog = screen.getByRole("dialog", { name: "Revert this hunk" });
    // The exact patch that goes, not only its header.
    expect(dialog.querySelector("pre")?.textContent).toBe("@@ -3 +3 @@\n-before\n+after\n");
    fireEvent.click(screen.getByRole("button", { name: "Revert reviewed hunk" }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("Reverted one hunk in review.txt."));
    expect(rpc.callAgentd).toHaveBeenCalledWith("git.discardHunk", { sessionId: "session-1", expectedRevision: "review-1", path: "review.txt", hunkId: "working-1" });
    expect(onMutated).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(rpc.callAgentd).toHaveBeenLastCalledWith("git.mutate", { sessionId: "session-1", expectedRevision: "after-revert", kind: "undo_destructive", paths: [] });
    expect(onMutated).toHaveBeenCalledTimes(2);
  });

  it("keeps saying what it did once the file has no hunk left", async () => {
    const { rerender } = render(<GitDiffReview diff={diff} onError={vi.fn()} onMutated={vi.fn()} sessionId="session-1" />);
    fireEvent.click(screen.getByRole("button", { name: "Review revert" }));
    fireEvent.click(screen.getByRole("button", { name: "Revert reviewed hunk" }));
    await waitFor(() => expect(screen.getByRole("status")).toBeTruthy());
    rerender(<GitDiffReview diff={{ ...diff, revision: "after-revert", patch: "", hunks: [] }} onError={vi.fn()} onMutated={vi.fn()} sessionId="session-1" />);
    expect(screen.getByRole("status").textContent).toContain("Reverted one hunk in review.txt.");
    expect(screen.getByRole("button", { name: "Undo" })).toBeTruthy();
    expect(screen.getByText("This change has no text diff.")).toBeTruthy();
  });

  it("says why when the service refuses, and leaves nothing to undo", async () => {
    const onError = vi.fn();
    rpc.callAgentd.mockRejectedValueOnce(new Error("cannot discard hunks while a turn is running"));
    render(<GitDiffReview diff={diff} onError={onError} onMutated={vi.fn()} sessionId="session-1" />);
    fireEvent.click(screen.getByRole("button", { name: "Review revert" }));
    fireEvent.click(screen.getByRole("button", { name: "Revert reviewed hunk" }));
    await waitFor(() => expect(onError).toHaveBeenCalled());
    expect(screen.queryByRole("status")).toBeNull();
  });
});
