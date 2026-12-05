// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { placeOf } from "./conversationPlace";
import type { DurableSession } from "./generated/DurableSession";
import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ManagedWorktree } from "./generated/ManagedWorktree";
import type { SessionMoveOperation } from "./generated/SessionMoveOperation";
import type { SessionMovePreview } from "./generated/SessionMovePreview";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call, listenAgentdNotifications: async () => () => undefined }));
import { LocaleProvider } from "./locale";
import { ArchivedWorktreeNotice, MoveChoices, SessionMoveDialog, UnfinishedMoveNotice } from "./SessionMove";
import { WorktreeManager } from "./WorktreeManager";

beforeEach(() => { vi.clearAllMocks(); });
afterEach(cleanup);

// The checklist's slugify task in collab-playground, as the pictures of 2026-10-20 had it.
const repo = "/home/person/collab-playground";
const worktreePath = "/home/person/.local/state/synchord/worktrees/7d3e5b0c";
const MAIN = "2d092e9b1c4a5f6e7d8c9b0a1f2e3d4c5b6a7980";
const AHEAD = "7c41e9a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6";
const OTHER = "0f5e1c2a-9b8d-4c7e-a6f5-3d2c1b0a9e8f";
const worktree = (extra: Partial<ManagedWorktree> = {}): ManagedWorktree => ({
  id: "w1", repositoryPath: repo, workspacePath: worktreePath, branch: "synchord/slugify", head: MAIN, revision: "w-rev",
  dirty: false, locked: false, prunable: false, sourceDirtyAtCreation: false, source: "ref", carriedPaths: [], sessionIds: [], ...extra,
} as ManagedWorktree);
const listing = (extra: Partial<ListManagedWorktreesResponse> = {}): ListManagedWorktreesResponse => ({
  repositoryPath: repo, repositoryRevision: "digest-1", workspaceHead: MAIN, repositoryDirty: true,
  stagedPaths: [], unstagedPaths: ["app/slug.py"], untrackedPaths: ["tests/test_slug.py"],
  worktreeincludeRules: [], worktreeincludePaths: [], worktrees: [worktree()], ...extra,
});
const preview = (extra: Partial<SessionMovePreview> = {}): SessionMovePreview => ({
  sessionId: "c1", sourcePath: repo, targetPath: worktreePath, revision: "move-rev", sourceHead: MAIN, targetHead: MAIN, targetBranch: "refs/heads/synchord/slugify",
  detachesTarget: false, changedPaths: ["README.md", "app/__init__.py", "app/slug.py", "tests/test_slug.py"], includedIgnoredPaths: [], requiresInterrupt: false, blockedReasons: [], ...extra,
});
// As the packaged build's acceptance read it: an untracked folder beside its file.
const changes = [
  { path: "app/slug.py", kind: "modified", staged: false, unstaged: true, status: " M" },
  { path: "tests", kind: "untracked", staged: false, unstaged: true, status: "??" },
  { path: "tests/test_slug.py", kind: "untracked", staged: false, unstaged: true, status: "??" },
];
const operation = (extra: Partial<SessionMoveOperation> = {}): SessionMoveOperation => ({
  operationId: "op-1", sessionId: "c1", sourcePath: repo, targetPath: worktreePath, phase: "completed", sourceSnapshotId: "s1", targetSnapshotId: "s2",
  interrupted: true, approvalsInvalidated: true, terminalsClosed: true, requiresRecovery: false, error: null, released: false, ...extra,
});
const sessions = [{ sessionId: OTHER, title: "Login rate-limit after 5 failures with tests" }] as DurableSession[];
const primary = () => placeOf(listing(), repo) as Extract<ReturnType<typeof placeOf>, { kind: "primary" }>;

it("knows a conversation in the main checkout, in a worktree, in one archived since, and in a folder it cannot move from", () => {
  expect(placeOf(listing(), repo)?.kind).toBe("primary");
  expect(placeOf(listing(), worktreePath)?.kind).toBe("worktree");
  const archived = listing({ worktrees: [worktree({ archive: { snapshotId: "snap", phase: "archived", revision: "a1", discardedIgnoredPaths: [] } })] });
  expect(placeOf(archived, worktreePath)?.kind).toBe("archived");
  // An archived worktree is no destination.
  expect((placeOf(archived, repo) as { worktrees: ManagedWorktree[] }).worktrees).toEqual([]);
  expect(placeOf(listing(), `${repo}/app`)).toBeUndefined();
  expect(placeOf(listing(), "/home/person/.local/state/synchord/run-worktrees/r1/m3")).toBeUndefined();
});

// The move: what goes, what it stops, then the move.
it("lists the uncommitted changes that go rather than every file, stops the running turn by its press, and moves", async () => {
  const onMoved = vi.fn();
  api.call.mockImplementation(async (method: string) => {
    if (method === "session.move.preview") return preview({ requiresInterrupt: true });
    if (method === "git.status") return { repository: true, branch: "main", head: MAIN, revision: "s1", changes };
    if (method === "session.move") return operation();
    return {};
  });
  render(<SessionMoveDialog agentName="Claude Code" destination={{ kind: "worktree", worktree: worktree() }} onClose={() => undefined} onMoved={onMoved} place={primary()} sessionId="c1" sessions={sessions} />);
  expect(screen.getByRole("heading", { name: "Move this conversation to worktree synchord/slugify?" })).toBeTruthy();
  await screen.findByText("Changes that go with it · 2 files");
  expect(api.call).toHaveBeenCalledWith("session.move.preview", { sessionId: "c1", targetPath: worktreePath, includeIgnoredPaths: [] });
  expect(screen.getByText("app/slug.py").closest("li")?.textContent).toContain("Unstaged");
  expect(screen.getByText("tests/test_slug.py").closest("li")?.textContent).toContain("Untracked");
  expect(screen.queryByText("README.md")).toBeNull();
  expect(screen.getByText("2d092e9 · same commit as here, branch kept")).toBeTruthy();
  expect(screen.getByText("Claude Code is answering: this turn stops first.")).toBeTruthy();
  expect(screen.getByText(/No \.worktreeinclude/)).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Stop this turn and move" }));
  await waitFor(() => expect(onMoved).toHaveBeenCalledWith(operation()));
  expect(api.call).toHaveBeenCalledWith("session.move", { sessionId: "c1", targetPath: worktreePath, expectedRevision: "move-rev", interrupt: true, includeIgnoredPaths: [] });
});

it("says the main checkout will be left detached and the service's refusals in the reader's language, a conversation by its title", async () => {
  api.call.mockImplementation(async (method: string) => {
    if (method === "session.move.preview") return preview({ sourcePath: worktreePath, targetPath: repo, sourceHead: AHEAD, targetHead: MAIN, targetBranch: "refs/heads/main", detachesTarget: true,
      blockedReasons: ["destination has staged, unstaged or untracked changes", `close the other live conversation ${OTHER} using these workspaces`] });
    if (method === "git.status") return { repository: true, branch: "synchord/slugify", head: AHEAD, revision: "s1", changes: [] };
    return {};
  });
  const place = placeOf(listing({ worktrees: [worktree({ head: AHEAD })] }), worktreePath) as Extract<ReturnType<typeof placeOf>, { kind: "worktree" }>;
  render(<LocaleProvider locale="zh-Hans"><SessionMoveDialog agentName="Claude Code" destination={{ kind: "primary" }} onClose={() => undefined} onMoved={() => undefined} place={place} sessionId="c1" sessions={sessions} /></LocaleProvider>);
  expect(screen.getByRole("heading", { name: "把这段对话搬回主检出？" })).toBeTruthy();
  await screen.findByText("主检出会停在 7c41e9a（分离的 HEAD）");
  expect(screen.getByText(/不会切到 synchord\/slugify，main 也不动/)).toBeTruthy();
  expect(screen.getByText("没有没提交的改动要带过去。")).toBeTruthy();
  expect(screen.getByText(/目的地有没提交的改动/)).toBeTruthy();
  expect(screen.getByText("先关掉在这两个文件夹里开着的另一段对话 「Login rate-limit after 5 failures with tests」。")).toBeTruthy();
  expect((screen.getByRole("button", { name: "搬回主检出" }) as HTMLButtonElement).disabled).toBe(true);
});

it("makes a new worktree from the commit before the review, and removes it again when the move is cancelled", async () => {
  const onClose = vi.fn();
  const made = worktree({ id: "w9", workspacePath: `${worktreePath}-new`, branch: "synchord/try", revision: "w9-rev" });
  api.call.mockImplementation(async (method: string) => {
    if (method === "git.worktree.list") return listing({ repositoryRevision: "digest-2", worktrees: [worktree(), made] });
    if (method === "git.worktree.create") return { worktree: made, source: "ref", carriedPaths: [], carriedStagedPaths: [], carriedUnstagedPaths: [], carriedUntrackedPaths: [], carriedIgnoredPaths: [] };
    if (method === "session.move.preview") return preview({ targetPath: made.workspacePath, targetBranch: "refs/heads/synchord/try" });
    if (method === "git.status") return { repository: true, branch: "main", head: MAIN, revision: "s1", changes };
    if (method === "git.worktree.remove") return { removed: true };
    return {};
  });
  render(<SessionMoveDialog agentName="Codex" destination={{ kind: "new" }} onClose={onClose} onMoved={() => undefined} place={primary()} sessionId="c1" sessions={[]} />);
  expect(screen.getByText(/makes the worktree from 2d092e9 first/)).toBeTruthy();
  const next = screen.getByRole("button", { name: "Next" }) as HTMLButtonElement;
  expect(next.disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: "Branch name" }), { target: { value: " synchord/try " } });
  fireEvent.click(next);
  await screen.findByRole("heading", { name: "Move this conversation to worktree synchord/try?" });
  expect(api.call).toHaveBeenCalledWith("git.worktree.create", { workspacePath: repo, expectedRepositoryRevision: "digest-2", branch: "synchord/try", source: "ref" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.move.preview", { sessionId: "c1", targetPath: made.workspacePath, includeIgnoredPaths: [] }));
  expect(screen.getByText(/made for this\. If you cancel, it is removed again/)).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(api.call).toHaveBeenCalledWith("git.worktree.remove", { id: "w9", expectedRevision: "w9-rev", deleteBranch: true });
});

it("shows a move that did not finish by where it stopped, and finishes it without another conversation", async () => {
  const onFinished = vi.fn();
  api.call.mockResolvedValue(operation());
  const stuck = operation({ phase: "committed", requiresRecovery: true, error: "workspace moved; strict native resume failed: No conversation found with session ID: 0b3f" });
  render(<UnfinishedMoveNotice agentName="Claude Code" onError={() => undefined} onFinished={onFinished} operation={stuck} place={primary()} sessions={[]} />);
  expect(screen.getByText("Its files are in worktree synchord/slugify; taking up Claude Code there failed:")).toBeTruthy();
  expect(screen.getByText(/strict native resume failed/)).toBeTruthy();
  expect(screen.getByText(/it never starts another one/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Finish moving" }));
  await waitFor(() => expect(onFinished).toHaveBeenCalledWith(operation()));
  expect(api.call).toHaveBeenCalledWith("session.move.recover", { operationId: "op-1" });
});

it("restores a conversation's archived worktree by the archive it shows", async () => {
  const onRestored = vi.fn();
  api.call.mockResolvedValue({ id: "w1", snapshotId: "snap", workspacePath: worktreePath, archived: false, detached: true });
  render(<ArchivedWorktreeNotice onError={() => undefined} onRestored={onRestored} sessions={[]} worktree={worktree({ head: AHEAD, archive: { snapshotId: "snap", phase: "archived", revision: "a1", discardedIgnoredPaths: [] } })} />);
  expect(screen.getByText(/at 7c41e9a \(detached HEAD\)/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Restore worktree" }));
  await waitFor(() => expect(onRestored).toHaveBeenCalled());
  expect(api.call).toHaveBeenCalledWith("git.worktree.restore", { id: "w1", expectedRevision: "a1" });
});

it("archives a worktree after its snapshot is reviewed, and restores an archived one", async () => {
  const archivedOne = worktree({ id: "w2", branch: "synchord/login-limit", workspacePath: `${worktreePath}-login`, head: AHEAD, archive: { snapshotId: "snap2", phase: "archived", revision: "a2", discardedIgnoredPaths: [] } });
  api.call.mockImplementation(async (method: string) => {
    if (method === "git.worktree.list") return listing({ repositoryDirty: false, unstagedPaths: [], untrackedPaths: [], worktrees: [worktree(), archivedOne] });
    if (method === "git.worktree.archivePreview") return { id: "w1", workspacePath: worktreePath, revision: "arch-rev", head: MAIN, paths: ["README.md", "app/slug.py", "tests/test_slug.py"], includedIgnoredPaths: [], blockedReasons: [], ignoredPaths: [], ignoredPathsTruncated: false, discardedIgnoredPaths: [] };
    return {};
  });
  render(<WorktreeManager onSelect={() => undefined} sessions={[]} workspacePath={repo} />);
  fireEvent.click(await screen.findByRole("button", { name: "Archive…" }));
  await screen.findByText(/Its 3 files and commits are saved in a snapshot first/);
  expect(api.call).toHaveBeenCalledWith("git.worktree.archivePreview", { id: "w1", includeIgnoredPaths: [], discardIgnoredPaths: [] });
  fireEvent.click(screen.getByRole("button", { name: "Archive" }));
  await screen.findByText("Archived synchord/slugify.");
  expect(api.call).toHaveBeenCalledWith("git.worktree.archive", { id: "w1", expectedRevision: "arch-rev", includeIgnoredPaths: [], discardIgnoredPaths: [] });

  expect(screen.getByText("Archived · 1")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Restore…" }));
  expect(screen.getByText(/at 7c41e9a \(detached HEAD\), with its staged and unstaged changes/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Restore" }));
  await screen.findByText("Restored synchord/login-limit.");
  expect(api.call).toHaveBeenCalledWith("git.worktree.restore", { id: "w2", expectedRevision: "a2" });
});

it("offers in the row menu only the worktrees the conversation can move to, and a new one", () => {
  const onMove = vi.fn();
  const onBack = vi.fn();
  const busy = worktree({ id: "w3", branch: "synchord/busy", workspacePath: `${worktreePath}-busy`, sessionIds: [OTHER] });
  const dirty = worktree({ id: "w4", branch: "synchord/dirty", workspacePath: `${worktreePath}-dirty`, dirty: true, head: AHEAD });
  // A worktree's listing says twelve characters of its HEAD, the workspace's head all forty.
  const place = placeOf(listing({ workspaceBranch: "main", worktrees: [worktree({ head: MAIN.slice(0, 12) }), busy, dirty] }), repo) as Extract<ReturnType<typeof placeOf>, { kind: "primary" }>;
  render(<MoveChoices onBack={onBack} onMove={onMove} place={place} />);
  expect(screen.getByText("This conversation runs in the main checkout · main · 2d092e9 · 2 uncommitted files")).toBeTruthy();
  expect((screen.getByRole("button", { name: /synchord\/busy.*Another conversation is open in it/ }) as HTMLButtonElement).disabled).toBe(true);
  expect((screen.getByRole("button", { name: /synchord\/dirty.*cannot take a conversation/ }) as HTMLButtonElement).disabled).toBe(true);
  expect(screen.getByRole("button", { name: /New worktree….*Made from 2d092e9/ })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: /synchord\/slugify.*same commit as here/ }));
  expect(onMove).toHaveBeenCalledWith({ kind: "worktree", worktree: worktree({ head: MAIN.slice(0, 12) }) });
  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  expect(onBack).toHaveBeenCalled();
});

it("gives up a move that cannot finish where it stands, said by how far it came", async () => {
  const onFinished = vi.fn();
  const released = operation({ phase: "committed", requiresRecovery: false, released: true, error: "workspace moved; strict native resume failed: refused" });
  api.call.mockResolvedValue(released);
  const stuck = operation({ phase: "committed", requiresRecovery: true, error: "workspace moved; strict native resume failed: refused" });
  render(<LocaleProvider locale="zh-Hans"><UnfinishedMoveNotice agentName="Claude Code" onError={() => undefined} onFinished={onFinished} operation={stuck} place={primary()} sessions={[]} /></LocaleProvider>);
  fireEvent.click(screen.getByRole("button", { name: "放弃这次搬家…" }));
  expect(screen.getByText(/这段对话就留在工作树 synchord\/slugify，文件也都在那里/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "继续搬完" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "确定放弃" }));
  await waitFor(() => expect(onFinished).toHaveBeenCalledWith(released));
  expect(api.call).toHaveBeenCalledWith("session.move.release", { operationId: "op-1" });
  cleanup();

  // Stopped while the files went across: both snapshots stay to set things right by hand.
  render(<UnfinishedMoveNotice agentName="Codex" onError={() => undefined} onFinished={onFinished} operation={operation({ phase: "applying", requiresRecovery: true, error: "Git operation is in progress (index.lock)" })} place={primary()} sessions={[]} />);
  fireEvent.click(screen.getByRole("button", { name: "Give up this move…" }));
  expect(screen.getByText(/may have moved only in part/)).toBeTruthy();
});

it("lists the ignored files an archive would lose, and archives once each is ticked to go with the folder", async () => {
  let ask: Record<string, unknown> = {};
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "git.worktree.list") return listing({ repositoryDirty: false, unstagedPaths: [], untrackedPaths: [], worktrees: [worktree()] });
    if (method === "git.worktree.archivePreview") {
      ask = params;
      const discard = (params.discardIgnoredPaths as string[]) ?? [];
      const all = ["__pycache__", "app/__pycache__"];
      return { id: "w1", workspacePath: worktreePath, revision: "arch-rev", head: MAIN, paths: ["README.md", "app/slug.py"], includedIgnoredPaths: [],
        blockedReasons: all.every((path) => discard.includes(path)) ? [] : ["ignored files are not in the snapshot; preserve them or explicitly select .worktreeinclude matches before archiving"],
        ignoredPaths: all, ignoredPathsTruncated: false, discardedIgnoredPaths: discard };
    }
    return {};
  });
  render(<LocaleProvider locale="zh-Hans"><WorktreeManager onSelect={() => undefined} sessions={[]} workspacePath={repo} /></LocaleProvider>);
  fireEvent.click(await screen.findByRole("button", { name: "归档…" }));
  await screen.findByText("快照不存的被忽略文件 · 2 项");
  // The list says what they need; the refusal is not said twice.
  expect(screen.queryByText(/里面有被忽略的文件/)).toBeNull();
  const archive = () => screen.getByRole("button", { name: "归档" }) as HTMLButtonElement;
  expect(archive().disabled).toBe(true);
  fireEvent.click(screen.getByRole("checkbox", { name: "一起删掉: __pycache__" }));
  await waitFor(() => expect(ask.discardIgnoredPaths).toEqual(["__pycache__"]));
  expect(archive().disabled).toBe(true);
  fireEvent.click(screen.getByRole("checkbox", { name: "一起删掉: app/__pycache__" }));
  await waitFor(() => expect(archive().disabled).toBe(false));
  fireEvent.click(archive());
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("git.worktree.archive", { id: "w1", expectedRevision: "arch-rev", includeIgnoredPaths: [], discardIgnoredPaths: ["__pycache__", "app/__pycache__"] }));
});
