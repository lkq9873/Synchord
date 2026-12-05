import { useRef, useState } from "react";

import { shortCommit, type ConversationPlace } from "./conversationPlace";
import type { GitBranchSummary } from "./generated/GitBranchSummary";
import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { SwitchWorkspaceBranchParams } from "./generated/SwitchWorkspaceBranchParams";
import type { SwitchWorkspaceBranchResponse } from "./generated/SwitchWorkspaceBranchResponse";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";
import { useComposerPopoverPosition } from "./useComposerPopoverPosition";
import { useDismissablePopover } from "./useDismissablePopover";
import { workspaceDisplayName } from "./workspacePaths";

/** A project folder, or one of its worktrees: where the branch and the worktree can be chosen. */
export type StartPlaceAt = Extract<ConversationPlace, { kind: "primary" | "worktree" }>;

const WORKTREE_KEY = "synchord.start.worktree.v1";

function storage(): Storage | undefined {
  try { return window.localStorage; } catch { return undefined; }
}

/** Whether a project starts its conversations in a new worktree, as last chosen for it. */
export function readStartWorktree(path: string): boolean {
  try {
    const chosen = JSON.parse(storage()?.getItem(WORKTREE_KEY) ?? "{}") as Record<string, unknown>;
    return chosen[path] === true;
  } catch { return false; }
}

export function writeStartWorktree(path: string, on: boolean) {
  try {
    const store = storage();
    if (!store) return;
    const chosen = JSON.parse(store.getItem(WORKTREE_KEY) ?? "{}") as Record<string, unknown>;
    if (on) chosen[path] = true; else delete chosen[path];
    store.setItem(WORKTREE_KEY, JSON.stringify(chosen));
  } catch { /* a convenience: without storage it is chosen each time */ }
}

/**
 * A new worktree's branch: synchord/ and the minute it was made, unique
 * among the project's branches.
 */
export function newWorktreeBranch(taken: readonly string[], now = new Date()): string {
  const two = (value: number) => String(value).padStart(2, "0");
  const stem = `synchord/${two(now.getMonth() + 1)}${two(now.getDate())}-${two(now.getHours())}${two(now.getMinutes())}`;
  if (!taken.includes(stem)) return stem;
  let count = 2;
  while (taken.includes(`${stem}-${count}`)) count += 1;
  return `${stem}-${count}`;
}

/**
 * The branch and the worktree, a chip of their own above the start page's
 * composer beside the Agent and the folder (the
 * row under the composer is the conversation's). With the worktree off a
 * branch is the project folder's own: choosing one switches the folder to
 * it, as a conversation's Git panel does, and one another worktree has is
 * shown and cannot be chosen. With it on, a branch is where the new worktree
 * starts and the folder stays as it is. A start in one of the project's
 * worktrees is said to be there, and turning the worktree off goes back to
 * the folder.
 */
export function StartBranch({ place, worktreeOn, base, disabled, onWorktree, onBase, onSwitched, onLeaveWorktree, onManageWorktrees }: {
  place: StartPlaceAt;
  /** A new worktree for the conversation, where the place is the project folder. */
  worktreeOn: boolean;
  /** Where that worktree starts: the folder's own branch until one is chosen. */
  base?: string;
  disabled?: boolean;
  onWorktree: (on: boolean) => void;
  onBase: (branch: string) => void;
  onSwitched: (branch: string) => void;
  onLeaveWorktree: () => void;
  onManageWorktrees: () => void;
}) {
  const text = useUiText();
  const copy = text.startPlace;
  const locale = useLocale();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [switching, setSwitching] = useState<string>();
  const [failure, setFailure] = useState<string>();
  const rootRef = useRef<HTMLDivElement>(null);
  const close = () => { setOpen(false); setQuery(""); setFailure(undefined); };
  useDismissablePopover(rootRef, open, close);
  // Where the window has room, as the composer's other menus open.
  const placement = useComposerPopoverPosition(rootRef, open, 300);
  const { listing } = place;
  const inWorktree = place.kind === "worktree";
  const branches = listing.branches;
  const current = inWorktree ? place.worktree.branch : listing.workspaceBranch ?? copy.detached(shortCommit(listing.workspaceHead));
  // Where a new worktree starts: the chosen branch, else what the folder has.
  const start = base ?? listing.workspaceBranch ?? shortCommit(listing.workspaceHead);
  const choosingStart = worktreeOn && !inWorktree;
  const dirty = listing.stagedPaths.length + listing.unstagedPaths.length > 0;
  const wanted = query.trim().toLocaleLowerCase();
  const matches = (branches ?? []).filter((branch) => !wanted || branch.name.toLocaleLowerCase().includes(wanted));
  // The folder's own branch first, then the rest as Git sorts them.
  const here = matches.filter((branch) => branch.current || !branch.checkedOutAt).sort((left, right) => Number(right.current) - Number(left.current));
  const elsewhere = matches.filter((branch) => !branch.current && branch.checkedOutAt);
  const chosen = (branch: GitBranchSummary) => choosingStart ? branch.name === start : branch.current;
  const label = inWorktree ? copy.inExisting(current) : choosingStart ? copy.inNew(start) : current;

  async function choose(branch: GitBranchSummary) {
    if (choosingStart) { onBase(branch.name); close(); return; }
    if (branch.current) { close(); return; }
    setSwitching(branch.name);
    setFailure(undefined);
    try {
      // Switched as the folder is now: the service checks it again.
      const fresh = await callAgentd<ListManagedWorktreesResponse>("git.worktree.list", { workspacePath: listing.repositoryPath });
      await callAgentd<SwitchWorkspaceBranchResponse>("git.switchBranch", {
        workspacePath: listing.repositoryPath, expectedRepositoryRevision: fresh.repositoryRevision, branch: branch.name,
      } satisfies SwitchWorkspaceBranchParams);
      onSwitched(branch.name);
      close();
    } catch (cause) {
      setFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setSwitching(undefined);
    }
  }

  const row = (branch: GitBranchSummary, locked: boolean) => <li key={branch.name}>
    <button aria-pressed={chosen(branch)} disabled={disabled || Boolean(switching) || locked} onClick={() => void choose(branch)}
      title={branch.checkedOutAt && !branch.current ? branch.checkedOutAt : undefined} type="button">
      <span>{branch.name}</span>
      {switching === branch.name ? <small>{copy.switching}</small>
        : chosen(branch) ? <Icon name="check" size={14} />
        : branch.checkedOutAt && !branch.current ? <small>{workspaceDisplayName(branch.checkedOutAt)}</small> : null}
    </button>
  </li>;

  return <div className="start-branch" ref={rootRef}>
    <button aria-expanded={open} aria-haspopup="dialog" aria-label={copy.chipLabel(label)} className="start-chip" disabled={disabled}
      onClick={() => (open ? close() : setOpen(true))} title={listing.repositoryPath} type="button">
      <Icon name={inWorktree || choosingStart ? "worktree" : "fork"} size={14} />
      <span className="start-chip-name">{label}</span>
      <span aria-hidden="true" className="composer-config-chevron"><Icon name="chevron" size={11} /></span>
    </button>
    {open && <div aria-label={copy.branch} className="start-branch-menu" role="dialog" style={placement}>
      {inWorktree ? <p className="start-place-note">{copy.worktreeExisting(current)}</p>
        : !branches ? <p className="start-place-note">{copy.unread}</p>
        : <>
          <input aria-label={copy.searchBranches} autoFocus className="workspace-selector-input" onChange={(event) => setQuery(event.target.value)}
            placeholder={copy.searchBranches} spellCheck={false} value={query} />
          {!choosingStart && dirty && <p className="start-place-note">{copy.dirty}</p>}
          {here.length > 0 && <ul className="start-place-list">{here.map((branch) => row(branch, !choosingStart && dirty && !branch.current))}</ul>}
          {elsewhere.length > 0 && <>
            <p className="start-place-label">{choosingStart ? copy.elsewhereOpen : copy.elsewhereLocked}</p>
            <ul className="start-place-list">{elsewhere.map((branch) => row(branch, !choosingStart))}</ul>
          </>}
          {matches.length === 0 && <p className="start-place-note">{copy.noMatches}</p>}
          {failure && <p className="start-place-note failure" role="alert">{failure}</p>}
          <p className="start-place-note">{choosingStart ? copy.baseNote : copy.switchNote}</p>
        </>}
      <div className="start-place">
        <label className="start-place-row start-place-switch">
          <Icon name="worktree" size={14} /><span>{copy.worktree}</span>
          <input checked={inWorktree || worktreeOn} className="team-switch" disabled={disabled} role="switch" type="checkbox"
            onChange={(event) => { if (inWorktree) { if (!event.target.checked) { onLeaveWorktree(); close(); } } else onWorktree(event.target.checked); }} />
        </label>
        {choosingStart && <p className="start-place-note">{copy.worktreeNew(start)}</p>}
        <button className="start-place-row secondary" disabled={disabled} onClick={() => { close(); onManageWorktrees(); }} type="button">{copy.manage}</button>
      </div>
    </div>}
  </div>;
}
