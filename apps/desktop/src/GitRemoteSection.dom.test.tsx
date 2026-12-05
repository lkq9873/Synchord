// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { GitRemoteSection } from "./GitRemoteSection";
import type { GetGitRemoteStatusResponse } from "./generated/GetGitRemoteStatusResponse";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

afterEach(cleanup);

const commit = { id: "c2c2c2c2", shortId: "c2c2c2c", author: "A", authoredAt: "2026-10-16", subject: "Revert one hunk" };
function remoteStatus(overrides: Partial<GetGitRemoteStatusResponse> = {}): GetGitRemoteStatusResponse {
  return {
    repository: true, revision: "remote-1", branch: "feature", head: "c2c2c2c2", dirty: false,
    remotes: [{ name: "origin", fetchUrl: "https://github.com/example/repo.git" }], selectedRemote: "origin",
    upstream: { remote: "origin", branch: "feature", refName: "origin/feature", ahead: 1, behind: 0 },
    baseBranch: "main", outgoingCommits: [commit],
    pullRequest: { available: true, ghAvailable: true, ghAuthenticated: true, remote: "origin", headBranch: "feature", baseBranch: "main", needsPush: true, title: "Revert one hunk", body: "- Revert one hunk", commits: [commit] },
    ...overrides,
  };
}
const view = (onChanged = vi.fn()) => render(<GitRemoteSection branch="feature" head="c2c2c2c2" onChanged={onChanged} onError={vi.fn()} refreshKey={0} revision="status-7" sessionId="session-1" />);

// Finishing Git work from the panel, each step reviewed
// first and tied to the state the panel shows.
describe("pushing and proposing from the Changes panel", () => {
  beforeEach(() => rpc.callAgentd.mockReset());

  it("pushes the branch it shows, to the remote it shows, after a review of the commits", async () => {
    const onChanged = vi.fn();
    rpc.callAgentd.mockImplementation(async (method: string) => method === "git.remoteStatus" ? remoteStatus()
      : { status: { repository: true, revision: "status-8", changes: [] }, remoteStatus: remoteStatus({ upstream: { remote: "origin", branch: "feature", refName: "origin/feature", ahead: 0, behind: 0 }, outgoingCommits: [] }), remote: "origin", branch: "feature", upstream: "origin/feature", setUpstream: false, summary: "Pushed feature to origin" });
    view(onChanged);
    expect(await screen.findByText("origin/feature · 1 ahead · 0 behind")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Push" }));
    const dialog = screen.getByRole("dialog", { name: "Push feature to origin" });
    expect(dialog.textContent).toContain("Revert one hunk");
    fireEvent.click(dialog.querySelector<HTMLButtonElement>("button.primary")!);
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("Pushed feature to origin."));
    expect(rpc.callAgentd).toHaveBeenCalledWith("git.push", { sessionId: "session-1", expectedRevision: "status-7", remote: "origin", branch: undefined });
    expect(onChanged).toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Push" }).hasAttribute("disabled")).toBe(true);
  });

  it("opens a pull request with the prepared words, as edited, and links only an https address", async () => {
    rpc.callAgentd.mockImplementation(async (method: string) => method === "git.remoteStatus" ? remoteStatus()
      : { status: { repository: true, revision: "status-8", changes: [] }, remoteStatus: remoteStatus(), remote: "origin", headBranch: "feature", baseBranch: "main", title: "Undo a hunk", url: "https://github.com/example/repo/pull/12", number: 12, pushed: true, setUpstream: false, summary: "Created" });
    view();
    fireEvent.click(await screen.findByRole("button", { name: "Create pull request" }));
    const dialog = screen.getByRole("dialog", { name: "Pull request: feature → main" });
    expect(dialog.textContent).toContain("The branch is pushed to origin first.");
    const title = dialog.querySelector<HTMLInputElement>('input[type="text"]')!;
    expect(title.value).toBe("Revert one hunk");
    fireEvent.change(title, { target: { value: "Undo a hunk" } });
    fireEvent.click(dialog.querySelector<HTMLInputElement>('input[type="checkbox"]')!);
    fireEvent.click(dialog.querySelector<HTMLButtonElement>("button.primary")!);
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("Created pull request #12."));
    expect(rpc.callAgentd).toHaveBeenCalledWith("git.createPullRequest", { sessionId: "session-1", expectedRevision: "status-7", remote: "origin", baseBranch: "main", headBranch: "feature", title: "Undo a hunk", body: "- Revert one hunk", draft: true });
    expect(screen.getByRole("link").getAttribute("href")).toBe("https://github.com/example/repo/pull/12");
  });

  it("says why no pull request can be made, and signs nothing in", async () => {
    rpc.callAgentd.mockResolvedValue(remoteStatus({ pullRequest: { available: false, ghAvailable: true, ghAuthenticated: false, unavailableReason: "gh_not_authenticated", needsPush: false, title: "", body: "", commits: [] } }));
    view();
    expect(await screen.findByText("No pull request: gh is not signed in. Run gh auth login in a terminal, then refresh.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Create pull request" }).hasAttribute("disabled")).toBe(true);
    expect(rpc.callAgentd.mock.calls.map(([method]) => method)).toEqual(["git.remoteStatus"]);
  });

  it("pushes a detached head only to a branch named for it", async () => {
    rpc.callAgentd.mockResolvedValue(remoteStatus({ branch: undefined, upstream: undefined }));
    view();
    fireEvent.click(await screen.findByRole("button", { name: "Push" }));
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain("Not on a branch: name the branch to push");
    const push = dialog.querySelector<HTMLButtonElement>("button.primary")!;
    expect(push.disabled).toBe(true);
    fireEvent.change(dialog.querySelector<HTMLInputElement>('input[type="text"]')!, { target: { value: "rescue" } });
    expect(push.disabled).toBe(false);
    expect(dialog.textContent).toContain("Sets the upstream to origin/rescue.");
  });

  it("is quiet where the repository has no remote", async () => {
    rpc.callAgentd.mockResolvedValue(remoteStatus({ remotes: [], selectedRemote: undefined, upstream: undefined }));
    view();
    expect(await screen.findByText("This repository has no remote.")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });
});
