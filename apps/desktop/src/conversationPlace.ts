import { useEffect, useState } from "react";

import type { ListManagedWorktreesResponse } from "./generated/ListManagedWorktreesResponse";
import type { ManagedWorktree } from "./generated/ManagedWorktree";
import { callAgentd } from "./rpc";

/**
 * Where a conversation runs, as moving it needs to know: the main
 * checkout of a repository, one of its Synchord-managed worktrees, or such a
 * worktree archived since. The service moves a conversation only between
 * the main checkout and a managed worktree of the same repository, so a
 * folder that is neither -- no repository, a subfolder, a run's own
 * worktree, a worktree made outside Synchord -- has no place here.
 */
export type ConversationPlace =
  | { kind: "primary"; listing: ListManagedWorktreesResponse; worktrees: ManagedWorktree[] }
  | { kind: "worktree"; listing: ListManagedWorktreesResponse; worktree: ManagedWorktree }
  | { kind: "archived"; listing: ListManagedWorktreesResponse; worktree: ManagedWorktree };

export function placeOf(listing: ListManagedWorktreesResponse, workspacePath: string): ConversationPlace | undefined {
  if (workspacePath === listing.repositoryPath) return { kind: "primary", listing, worktrees: listing.worktrees.filter((worktree) => !worktree.archive) };
  const worktree = listing.worktrees.find((each) => each.workspacePath === workspacePath);
  if (!worktree) return undefined;
  return worktree.archive ? { kind: "archived", listing, worktree } : { kind: "worktree", listing, worktree };
}

/**
 * A worktree a conversation in the main checkout can move to: one the
 * service would not refuse for its own state. Its other refusals (another
 * conversation open in either folder, a run that owns it) come with the
 * review, in the service's words.
 */
export function canReceive(worktree: ManagedWorktree): boolean {
  // One Git refuses to read is no place to move into, whatever the fallback
  // says of `prunable`.
  return !worktree.archive && !worktree.statusError && !worktree.dirty && !worktree.locked && !worktree.prunable;
}

/** Seven characters of a commit, as Git abbreviates it. */
export function shortCommit(head: string | undefined): string {
  return head ? head.trim().slice(0, 7) : "";
}

/**
 * The same commit, however each was written: a worktree's listing carries
 * twelve characters of its HEAD, the listed workspace's head all forty.
 */
export function sameCommit(left: string | undefined, right: string | undefined): boolean {
  const a = left?.trim().toLowerCase() ?? "";
  const b = right?.trim().toLowerCase() ?? "";
  return a.length >= 7 && b.length >= 7 && (a.startsWith(b) || b.startsWith(a));
}

/**
 * Reads the place of the conversation in view. A managed worktree is listed
 * from its own folder; one archived since has no folder, so its project's
 * main checkout is asked instead.
 */
export function useConversationPlace(workspacePath: string | undefined, projectPath: string | undefined, enabled: boolean, refreshKey: number): ConversationPlace | undefined {
  const [place, setPlace] = useState<ConversationPlace>();
  useEffect(() => {
    setPlace(undefined);
    if (!enabled || !workspacePath) return;
    let current = true;
    const read = (path: string) => callAgentd<ListManagedWorktreesResponse>("git.worktree.list", { workspacePath: path });
    void (async () => {
      let listing: ListManagedWorktreesResponse | undefined;
      try {
        listing = await read(workspacePath);
      } catch {
        if (projectPath && projectPath !== workspacePath) listing = await read(projectPath).catch(() => undefined);
      }
      if (current && listing && Array.isArray(listing.worktrees)) setPlace(placeOf(listing, workspacePath));
    })().catch(() => undefined);
    return () => { current = false; };
  }, [enabled, projectPath, refreshKey, workspacePath]);
  return place;
}
