// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ManagedWorktree } from "./generated/ManagedWorktree";
import type { WorktreeSetupResult } from "./generated/WorktreeSetupResult";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call }));
import { WorktreeCreate } from "./WorktreeCreate";
import { WorktreeManager } from "./WorktreeManager";

beforeEach(() => { vi.clearAllMocks(); });
afterEach(cleanup);

const repo = "/home/person/app";
const setupResult = (extra: Partial<WorktreeSetupResult> = {}): WorktreeSetupResult => ({
  command: "npm ci", status: "passed", exitCode: 0, stdoutTail: "", stderrTail: "", outputBytes: 0, outputTruncated: false, elapsedMs: 9_000, ...extra,
} as WorktreeSetupResult);
const worktree = (extra: Partial<ManagedWorktree> = {}): ManagedWorktree => ({
  id: "w2", repositoryPath: repo, workspacePath: `${repo}-worktrees/fix-auth`, branch: "synchord/fix-auth", head: "4f2a9c1", revision: "r2",
  dirty: true, locked: false, prunable: false, sourceDirtyAtCreation: true, source: "current_changes", carriedPaths: [], sessionIds: [], ...extra,
} as ManagedWorktree);
const listing = (extra: Partial<ListManagedWorktreesResponse> = {}): ListManagedWorktreesResponse => ({
  // The revision is a digest of HEAD and the status; the commit is the head.
  repositoryPath: repo, repositoryRevision: "9d0c3be52a71f6e4", workspaceHead: "4f2a9c1e8b7d55a0c3f1d2e9b6a7c8d9e0f1a2b3", repositoryDirty: true,
  stagedPaths: ["src/a.ts"], unstagedPaths: ["src/b.ts", "README.md"], untrackedPaths: ["src/new.ts"],
  worktreeincludeRules: [".env.local"], worktreeincludePaths: [".env.local"],
  worktreeSetup: { enabled: true, command: "npm ci", timeoutSeconds: 300 }, worktrees: [], ...extra,
});

// What a new worktree does: a new
// worktree from the commit or with the current changes, what goes with it
// said first, the project's setup run after, and a failed setup kept and run
// again.
it("starts from the commit unless asked for the current changes, says what goes with it, and runs a failed setup again", async () => {
  const onCreated = vi.fn();
  api.call.mockImplementation(async (method: string) => method === "git.worktree.create"
    ? { worktree: worktree(), source: "current_changes", carriedPaths: ["src/a.ts", "src/b.ts", "README.md", "src/new.ts", ".env.local"],
      carriedStagedPaths: [], carriedUnstagedPaths: [], carriedUntrackedPaths: [], carriedIgnoredPaths: [".env.local"],
      setup: setupResult({ status: "failed", exitCode: 1, elapsedMs: 3_000, stderrTail: "npm ERR! missing script" }) }
    : { worktree: worktree(), setup: setupResult() });
  render(<WorktreeCreate onCreated={onCreated} onOpen={() => undefined} state={listing()} />);
  expect((screen.getByRole("radio", { name: /The current commit 4f2a9c1/ }) as HTMLInputElement).checked).toBe(true);
  expect(screen.queryByText("Staged · 1")).toBeNull();
  fireEvent.click(screen.getByRole("radio", { name: /The current changes/ }));
  expect(screen.getByText("Staged · 1")).toBeTruthy();
  expect(screen.getByText("Unstaged · 2")).toBeTruthy();
  expect(screen.getByText("Untracked · 1")).toBeTruthy();
  expect(screen.getByText("With 1 ignored file its .worktreeinclude names")).toBeTruthy();
  expect(screen.getByText("npm ci")).toBeTruthy();
  expect(screen.getByText(/up to 5 min/)).toBeTruthy();

  const create = screen.getByRole("button", { name: "Create worktree" }) as HTMLButtonElement;
  expect(create.disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: "Branch" }), { target: { value: " synchord/fix-auth " } });
  fireEvent.click(create);
  await screen.findByText(/Setup failed \(exit code 1\) after 3 s\./);
  expect(api.call).toHaveBeenCalledWith("git.worktree.create", { workspacePath: repo, expectedRepositoryRevision: "9d0c3be52a71f6e4", branch: "synchord/fix-auth", source: "current_changes" });
  expect(screen.getByText(/Created synchord\/fix-auth, 5 files carried\./)).toBeTruthy();
  expect(screen.getByText("npm ERR! missing script")).toBeTruthy();
  expect(onCreated).toHaveBeenCalledTimes(1);

  fireEvent.click(screen.getByRole("button", { name: "Run setup again" }));
  await screen.findByText(/Setup passed in 9 s\./);
  expect(api.call).toHaveBeenLastCalledWith("git.worktree.setup", { id: "w2" });
  expect(screen.queryByRole("button", { name: "Run setup again" })).toBeNull();
  expect(onCreated).toHaveBeenCalledTimes(2);
});

it("has nothing to carry without changes, and refuses while .worktreeinclude has a problem", () => {
  render(<WorktreeCreate onCreated={() => undefined} onOpen={() => undefined} state={listing({ stagedPaths: [], unstagedPaths: [], untrackedPaths: [], worktreeSetup: undefined })} />);
  expect((screen.getByRole("radio", { name: /The current changes/ }) as HTMLInputElement).disabled).toBe(true);
  expect(screen.getByText("Nothing uncommitted here")).toBeTruthy();
  expect(screen.getByText("This project has no setup command")).toBeTruthy();
  cleanup();

  render(<WorktreeCreate onCreated={() => undefined} onOpen={() => undefined} state={listing({ worktreeincludeError: "rule README.md matched no ignored file" })} />);
  expect(screen.getByRole("alert").textContent).toContain("rule README.md matched no ignored file");
  fireEvent.change(screen.getByRole("textbox", { name: "Branch" }), { target: { value: "synchord/x" } });
  expect((screen.getByRole("button", { name: "Create worktree" }) as HTMLButtonElement).disabled).toBe(true);
});

it("offers a kept worktree whose setup failed to run it again, and lists it afresh", async () => {
  let failed = true;
  api.call.mockImplementation(async (method: string) => {
    if (method === "git.worktree.list") return listing({ worktrees: [worktree({ setup: setupResult({ status: failed ? "failed" : "passed", exitCode: failed ? 1 : 0 }) })] });
    if (method === "git.worktree.setup") { failed = false; return { worktree: worktree(), setup: setupResult() }; }
    return {};
  });
  render(<WorktreeManager onSelect={() => undefined} sessions={[]} workspacePath={repo} />);
  const again = await screen.findByRole("button", { name: "Run setup again" });
  expect(screen.getByText(/setup failed/)).toBeTruthy();
  fireEvent.click(again);
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("git.worktree.setup", { id: "w2" }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Run setup again" })).toBeNull());
});

// Windows Git refusing a WSL folder's worktree as of dubious ownership (Codex's
// round): not "Clean", Git's own words under the row as Changes
// shows them, and what would run Git on it held.
it("says when Git does not trust a worktree, with Git's words, and holds what would fail", async () => {
  const gitSaid = "fatal: detected dubious ownership in repository at '//wsl.localhost/Ubuntu/home/person/app-worktrees/fix-auth'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory '%(prefix)///wsl.localhost/Ubuntu/home/person/app-worktrees/fix-auth'";
  api.call.mockImplementation(async (method: string) => method === "git.worktree.list"
    ? listing({ worktrees: [worktree({ dirty: false, prunable: true, statusError: { message: gitSaid, data: { kind: "dubious_ownership" } } })] })
    : {});
  const onSelect = vi.fn();
  render(<WorktreeManager onSelect={onSelect} sessions={[]} workspacePath={repo} />);
  const note = await screen.findByRole("note");
  expect(note.textContent).toContain("Windows Git does not trust this worktree's owner (dubious ownership)");
  expect(note.querySelector("pre")?.textContent).toBe(gitSaid);
  expect(screen.getByText(/Git does not trust it/)).toBeTruthy();
  expect(screen.queryByText(/^Clean/)).toBeNull();
  for (const name of ["Merge…", "Archive…", "Remove…"]) {
    const button = screen.getByRole("button", { name }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(button.title).toBe("Git has to trust this folder first: see below");
  }
  // Opening it is no Git operation: still offered.
  fireEvent.click(screen.getByRole("button", { name: /synchord\/fix-auth/ }));
  expect(onSelect).toHaveBeenCalledWith(`${repo}-worktrees/fix-auth`);
});
