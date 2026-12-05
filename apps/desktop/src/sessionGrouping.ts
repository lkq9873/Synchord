import type { DurableSession } from "./generated/DurableSession";

export const SESSION_GROUPINGS = ["none", "workspace", "agent", "state"] as const;
export const SESSION_ORDERS = ["recency", "name"] as const;

export type SessionGrouping = typeof SESSION_GROUPINGS[number];
export type SessionOrder = typeof SESSION_ORDERS[number];

export interface SessionGroup {
  key: string;
  label: string;
  sessions: DurableSession[];
}

function displayName(session: DurableSession): string {
  return session.title.trim() || workspaceName(session.workspacePath);
}

function workspaceName(path: string): string {
  // As WSL or Windows writes it.
  const trimmed = path.replace(/[\\/]+$/u, "");
  return trimmed.slice(Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\")) + 1) || trimmed || path;
}

/**
 * The heading a session sits under.
 *
 * `state` deliberately has three buckets rather than one per runtime value: the
 * question it answers is "what still needs me", and a live session that is
 * thinking is not in a different bucket from one that is idle.
 */
function groupOf(session: DurableSession, grouping: SessionGrouping, liveIds: ReadonlySet<string>, projectNames: ReadonlyMap<string, string>, listing: (session: DurableSession) => string): { key: string; label: string } {
  switch (grouping) {
    case "workspace": {
      const path = listing(session);
      return { key: path, label: projectNames.get(path) ?? workspaceName(path) };
    }
    case "agent":
      return { key: session.agent, label: session.agent };
    case "state":
      if (session.archived) return { key: "archived", label: "archived" };
      return liveIds.has(session.sessionId)
        ? { key: "live", label: "live" }
        : { key: "idle", label: "idle" };
    case "none":
      return { key: "", label: "" };
  }
}

/**
 * Sessions in reading order, grouped and sorted.
 *
 * Favourites stay above everything inside their group, whichever order is
 * chosen: a favourite is a manual pin and outranks both recency and the
 * alphabet. That was already true of the flat list and stays true here.
 *
 * Groups are ordered by their strongest member rather than alphabetically, so
 * the folder you were last in is at the top instead of the one beginning with
 * "a". Under `name` they are alphabetical, because that is what was asked for.
 *
 * `projectNames` maps a project's folder to the name the person gave it: a
 * named project is headed, and ordered, by that name instead of its folder's.
 * `listing` says which project's folder heads a conversation: where it runs,
 * unless it was filed under another.
 */
export function groupSessions(
  sessions: readonly DurableSession[],
  grouping: SessionGrouping,
  order: SessionOrder,
  liveIds: ReadonlySet<string> = new Set(),
  projectNames: ReadonlyMap<string, string> = new Map(),
  listing: (session: DurableSession) => string = (session) => session.workspacePath,
): SessionGroup[] {
  const compare = (left: DurableSession, right: DurableSession) =>
    Number(right.favorite) - Number(left.favorite)
    || (order === "name"
      // The row's own fallback, not the raw path: an unnamed session shows its
      // folder, and sorting it by "/home/..." would file every one of them
      // under punctuation instead of under the name the reader can see.
      ? displayName(left).localeCompare(displayName(right))
      : right.updatedAtUnixMs - left.updatedAtUnixMs);

  if (grouping === "none") {
    return [{ key: "", label: "", sessions: [...sessions].sort(compare) }];
  }

  const groups = new Map<string, SessionGroup>();
  for (const session of sessions) {
    const { key, label } = groupOf(session, grouping, liveIds, projectNames, listing);
    const existing = groups.get(key);
    if (existing) existing.sessions.push(session);
    else groups.set(key, { key, label, sessions: [session] });
  }
  for (const group of groups.values()) group.sessions.sort(compare);

  const ranked = [...groups.values()];
  ranked.sort((left, right) => {
    if (order === "name") return left.label.localeCompare(right.label);
    const strongest = (group: SessionGroup) =>
      Math.max(...group.sessions.map((session) => session.updatedAtUnixMs));
    return strongest(right) - strongest(left);
  });
  return ranked;
}
