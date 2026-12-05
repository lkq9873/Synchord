// @vitest-environment jsdom

import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

import { GitPanel } from "./GitPanel";

describe("GitPanel", () => {
  beforeEach(() => {
    rpc.callAgentd.mockReset();
    rpc.callAgentd.mockImplementation(async (method: string) => {
      if (method === "git.status") {
        return {
          repository: true,
          branch: "main",
          head: "abc1234",
          revision: "rev-1",
          changes: [
            { path: "tracked.txt", kind: "modified", staged: false, unstaged: true, status: " M" },
            { path: "scratch.txt", kind: "untracked", staged: false, unstaged: true, status: "??" },
          ],
        };
      }
      if (method === "git.history") {
        return {
          branches: [
            { name: "main", head: "abc1234", current: true },
            { name: "feature", head: "def5678", current: false },
          ],
          commits: [{ id: "abc", shortId: "abc1234", author: "Test", authoredAt: "now", subject: "initial" }],
        };
      }
      throw new Error(`unexpected method ${method}`);
    });
  });

  it("offers reviewed discard, untracked deletion, and local branch switch", async () => {
    const user = userEvent.setup();
    render(
      <GitPanel
        onError={() => undefined}
        onOpenDiff={() => undefined}
        refreshKey={0}
        sessionId="session-1"
      />,
    );
    await waitFor(() => expect(screen.getByLabelText("Select tracked.txt")).toBeTruthy());
    expect((screen.getByRole("button", { name: "Discard" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Delete untracked" }) as HTMLButtonElement).disabled).toBe(true);
    await user.click(screen.getByLabelText("Select tracked.txt"));
    expect((screen.getByRole("button", { name: "Discard" }) as HTMLButtonElement).disabled).toBe(false);
    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(screen.getByRole("dialog", { name: "Confirm discard working-tree changes" })).toBeTruthy();
    expect(screen.getByText(/This restores HEAD into the working tree/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Hard reset HEAD" })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await user.click(screen.getByRole("button", { name: "Switch to feature" }));
    expect(screen.getByRole("dialog", { name: "Confirm switch branch" })).toBeTruthy();
    expect(screen.getByText(/Switch to local branch feature/)).toBeTruthy();
  });

  it("does not let a slow previous session overwrite the current Git view", async () => {
    let resolveOld: ((value: unknown) => void) | undefined;
    rpc.callAgentd.mockImplementation((method: string, params: { sessionId: string }) => {
      if (method === "git.status" && params.sessionId === "session-old") {
        return new Promise((resolve) => { resolveOld = resolve; });
      }
      if (method === "git.status") {
        return Promise.resolve({ repository: true, branch: "new-branch", head: "new", revision: "new-rev", changes: [] });
      }
      if (method === "git.history") return Promise.resolve({ branches: [], commits: [] });
      throw new Error(`unexpected method ${method}`);
    });
    const view = render(<GitPanel onError={() => undefined} onOpenDiff={() => undefined} refreshKey={0} sessionId="session-old" />);
    view.rerender(<GitPanel onError={() => undefined} onOpenDiff={() => undefined} refreshKey={0} sessionId="session-new" />);
    await waitFor(() => expect(screen.getByText("new-branch")).toBeTruthy());

    await act(async () => resolveOld?.({ repository: true, branch: "old-branch", head: "old", revision: "old-rev", changes: [] }));
    expect(screen.queryByText("old-branch")).toBeNull();
    expect(screen.getByText("new-branch")).toBeTruthy();
  });

  // A WSL folder opened as a Windows project: Windows Git refuses it, and the
  // service names why in the error's data. Said in the panel, with
  // Git's own line to add, not a failure toast nor "not a repository".
  it("says Git does not trust the folder's owner, with Git's own words, and no failure toast", async () => {
    const gitSaid = "fatal: detected dubious ownership in repository at '//wsl.localhost/Ubuntu/home/person/site'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory '%(prefix)///wsl.localhost/Ubuntu/home/person/site'";
    rpc.callAgentd.mockImplementation(async (method: string) => {
      if (method === "git.status") throw Object.assign(new Error(`remote RPC error -32011: ${gitSaid}`), { code: -32011, data: { kind: "dubious_ownership" } });
      throw new Error(`unexpected method ${method}`);
    });
    const onError = vi.fn();
    render(<GitPanel onError={onError} onOpenDiff={() => undefined} refreshKey={0} sessionId="session-1" />);
    const note = await screen.findByRole("note");
    expect(note.textContent).toContain("Windows Git does not trust this folder's owner");
    expect(note.querySelector("pre")?.textContent).toBe(gitSaid);
    expect(screen.queryByText("Git status unavailable.")).toBeNull();
    expect(onError).not.toHaveBeenCalled();
  });
});
