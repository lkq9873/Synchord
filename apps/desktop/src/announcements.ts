import type { SessionEvent } from "./generated/SessionEvent";

/** An Agent's product announcement, as Grok Build sends one before its first turn. */
export interface Announcement {
  id: string;
  title: string;
  message: string;
  severity: string;
  dismissible: boolean;
  /** The service's own words, read in the reader's language. */
  service?: true;
}

const DISMISSED = "synchord.dismissedAnnouncements";
const NOTICE = "notice:";

/**
 * The announcements a conversation has had, the latest of each id. They open
 * no turn, so they are not in any turn's
 * timeline; the conversation shows them above its composer until put away.
 *
 * So does a warning the service gives about the conversation itself, outside
 * any turn (that it reopened with the settings Synchord kept, not the ones its
 * saved record showed): it asks the reader to look before going on, so it
 * stands until the next turn starts or it is put away.
 */
export function announcementsOf(events: readonly SessionEvent[]): Announcement[] {
  const latest = new Map<string, Announcement>();
  for (const { event, seq, sessionId, turnId } of events) {
    if (event.type === "turn_started") {
      for (const id of [...latest.keys()]) if (id.startsWith(NOTICE)) latest.delete(id);
      continue;
    }
    if (event.type === "notice" && !turnId && event.level === "warning") {
      const id = `${NOTICE}${sessionId}:${seq}`;
      latest.set(id, { id, title: "", message: event.text, severity: event.level, dismissible: true, service: true });
      continue;
    }
    if (event.type !== "announcement") continue;
    latest.delete(event.id);
    latest.set(event.id, { id: event.id, title: event.title, message: event.message, severity: event.severity, dismissible: event.dismissible !== false });
  }
  return [...latest.values()];
}

/** Put-away announcements stay put away in this window; the Agent is not told. */
export function dismissedAnnouncements(): string[] {
  try {
    const kept = JSON.parse(localStorage.getItem(DISMISSED) ?? "[]");
    return Array.isArray(kept) ? kept.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

export function rememberDismissed(id: string): string[] {
  const next = [...dismissedAnnouncements().filter((kept) => kept !== id), id].slice(-200);
  try { localStorage.setItem(DISMISSED, JSON.stringify(next)); } catch { /* kept for this window only */ }
  return next;
}
