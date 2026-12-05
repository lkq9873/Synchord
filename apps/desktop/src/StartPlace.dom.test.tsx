// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { GitBranchSummary } from "./generated/GitBranchSummary";
import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ManagedWorktree } from "./generated/ManagedWorktree";
import { LocaleProvider } from "./locale";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call }));
import { StartBranch, newWorktreeBranch, readStartWorktree, writeStartWorktree, type StartPlaceAt } from "./StartPlace";

beforeEach(() => { vi.clearAllMocks(); localStorage.clear(); });
afterEach(cleanup);

const repo = "/home/person/app";
const branch = (name: string, extra: Partial<GitBranchSummary> = {}): GitBranchSummary => ({ name, head: "4f2a9c1", current: false, ...extra });
const BRANCHES = [branch("feature"), branch("main", { current: true, checkedOutAt: repo }), branch("other", { checkedOutAt: "/home/person/elsewhere" })];
const listing = (extra: Partial<ListManagedWorktreesResponse> = {}): ListManagedWorktreesResponse => ({
  repositoryPath: repo, repositoryRevision: "r1", workspaceHead: "4f2a9c1e8b7d55a0", workspaceBranch: "main", repositoryDirty: false,
  stagedPaths: [], unstagedPaths: [], untrackedPaths: [], worktreeincludeRules: [], worktreeincludePaths: [], worktrees: [], branches: BRANCHES, ...extra,
});
const primary = (extra: Partial<ListManagedWorktreesResponse> = {}): StartPlaceAt => ({ kind: "primary", listing: listing(extra), worktrees: [] });

function draw(place: StartPlaceAt, extra: Partial<Parameters<typeof StartBranch>[0]> = {}) {
  const props = { place, worktreeOn: false, onWorktree: vi.fn(), onBase: vi.fn(), onSwitched: vi.fn(), onLeaveWorktree: vi.fn(), onManageWorktrees: vi.fn(), ...extra };
  render(<StartBranch {...props} />);
  return props;
}
const menu = () => screen.getByRole("dialog", { name: "Branch" });
const choice = (name: string) => within(menu()).getByRole("button", { name: new RegExp(`^${name}`) }) as HTMLButtonElement;

// The branch chip above the start page's composer: with the worktree off a branch is the folder's own, switched
// there; another worktree's is shown and not offered.
it("switches the project folder to a branch, as the folder is now, and offers no branch another worktree has", async () => {
  api.call.mockImplementation(async (method: string) => method === "git.worktree.list" ? listing({ repositoryRevision: "r2" }) : { branch: "feature" });
  const props = draw(primary());
  fireEvent.click(screen.getByRole("button", { name: "Branch: main" }));
  // The folder's own first.
  expect(within(menu()).getAllByRole("button").filter((button) => button.closest(".start-place-list")).map((button) => button.textContent)).toEqual(["main", "feature", "otherelsewhere"]);
  expect(choice("main").getAttribute("aria-pressed")).toBe("true");
  expect(choice("other").disabled).toBe(true);
  expect(within(menu()).getByText("Checked out in another worktree")).toBeTruthy();
  expect(within(menu()).getByText("Choosing one switches the project folder to it.")).toBeTruthy();

  fireEvent.click(choice("feature"));
  await waitFor(() => expect(props.onSwitched).toHaveBeenCalledWith("feature"));
  // The revision read just then, not the one the menu was drawn from.
  expect(api.call).toHaveBeenNthCalledWith(1, "git.worktree.list", { workspacePath: repo });
  expect(api.call).toHaveBeenNthCalledWith(2, "git.switchBranch", { workspacePath: repo, expectedRepositoryRevision: "r2", branch: "feature" });
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("keeps the branch while the folder has changes, and says the service's refusal in the reader's words", async () => {
  draw(primary({ unstagedPaths: ["src/a.ts"] }));
  fireEvent.click(screen.getByRole("button", { name: "Branch: main" }));
  expect(choice("feature").disabled).toBe(true);
  expect(within(menu()).getByText(/Uncommitted changes/)).toBeTruthy();
  cleanup();

  api.call.mockImplementation(async (method: string) => {
    if (method === "git.worktree.list") return listing();
    throw new Error("a conversation is at work in this folder; switch its branch when it has finished");
  });
  const onSwitched = vi.fn();
  render(<LocaleProvider locale="zh-Hans"><StartBranch onBase={vi.fn()} onLeaveWorktree={vi.fn()} onManageWorktrees={vi.fn()} onSwitched={onSwitched}
    onWorktree={vi.fn()} place={primary()} worktreeOn={false} /></LocaleProvider>);
  fireEvent.click(screen.getByRole("button", { name: "分支：main" }));
  fireEvent.click(within(screen.getByRole("dialog", { name: "分支" })).getByRole("button", { name: /^feature/ }));
  expect((await screen.findByRole("alert")).textContent).toBe("这个文件夹里有对话正在干活；等它做完再换分支。");
  expect(onSwitched).not.toHaveBeenCalled();
});

it("with the worktree on, chooses where the new one starts, other worktrees' branches too, and switches nothing", () => {
  const props = draw(primary(), { worktreeOn: true, base: "other" });
  fireEvent.click(screen.getByRole("button", { name: "Branch: other · new worktree" }));
  expect((within(menu()).getByRole("switch", { name: "Worktree" }) as HTMLInputElement).checked).toBe(true);
  expect(within(menu()).getByText("Sending makes a new worktree from other; the project folder stays as it is.")).toBeTruthy();
  expect(choice("other").getAttribute("aria-pressed")).toBe("true");
  expect(within(menu()).getByText("In other worktrees")).toBeTruthy();
  fireEvent.click(choice("main"));
  expect(props.onBase).toHaveBeenCalledWith("main");
  expect(api.call).not.toHaveBeenCalled();

  fireEvent.click(screen.getByRole("button", { name: "Branch: other · new worktree" }));
  fireEvent.click(within(menu()).getByRole("switch", { name: "Worktree" }));
  expect(props.onWorktree).toHaveBeenCalledWith(false);
});

it("says a start in one of the project's worktrees is there, and turning the worktree off goes back to the folder", () => {
  const worktree = { id: "w1", repositoryPath: repo, workspacePath: `${repo}-wt`, branch: "synchord/fix", head: "1", revision: "r", dirty: false, locked: false, prunable: false,
    sourceDirtyAtCreation: false, source: "ref", carriedPaths: [], sessionIds: [] } as unknown as ManagedWorktree;
  const props = draw({ kind: "worktree", listing: listing({ workspaceBranch: "synchord/fix" }), worktree });
  fireEvent.click(screen.getByRole("button", { name: "Branch: synchord/fix · worktree" }));
  // A worktree's branch is its own: said, not offered.
  expect(within(menu()).queryByRole("textbox")).toBeNull();
  expect(within(menu()).getByText("Starts in the worktree synchord/fix; turn it off to go back to the project folder.")).toBeTruthy();
  fireEvent.click(within(menu()).getByRole("switch", { name: "Worktree" }));
  expect(props.onLeaveWorktree).toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Branch: synchord/fix · worktree" }));
  fireEvent.click(within(menu()).getByRole("button", { name: "Manage worktrees…" }));
  expect(props.onManageWorktrees).toHaveBeenCalled();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("names a new worktree's branch for its minute, unique among the project's, and remembers the switch per project", () => {
  const at = new Date(2026, 9, 24, 9, 5);
  expect(newWorktreeBranch(["main"], at)).toBe("synchord/1024-0905");
  expect(newWorktreeBranch(["synchord/1024-0905", "synchord/1024-0905-2"], at)).toBe("synchord/1024-0905-3");
  expect(readStartWorktree(repo)).toBe(false);
  writeStartWorktree(repo, true);
  expect(readStartWorktree(repo)).toBe(true);
  expect(readStartWorktree("/home/person/other")).toBe(false);
  writeStartWorktree(repo, false);
  expect(readStartWorktree(repo)).toBe(false);
});
