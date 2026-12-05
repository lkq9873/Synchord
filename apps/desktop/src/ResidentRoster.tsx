import { useEffect, useState } from "react";

import { choiceText } from "./choiceText";
import type { DurableSession } from "./generated/DurableSession";
import type { ListNativeSessionsResponse } from "./generated/ListNativeSessionsResponse";
import type { ResidentSession } from "./generated/ResidentSession";
import { useLocale, useUiText } from "./locale";
import { callAgentd } from "./rpc";

/** Grok Build's own words in its list (1.0.62): a session no process holds, one held and waiting. */
const DORMANT = "dormant";
const IDLE = "idle";
/** Words a held session at work may carry; unmeasured on 1.0.62, so any other is shown as Grok wrote it. */
const AT_WORK = new Set(["busy", "working", "running", "active", "streaming", "thinking", "processing"]);

/** The rows of a roster Grok holds on the process now. */
export function liveResidents(rows: readonly ResidentSession[] | undefined): ResidentSession[] {
  return (rows ?? []).filter((row) => row.resident || (row.activity !== undefined && row.activity !== DORMANT));
}

export interface RosterEntry {
  row: ResidentSession;
  /** The Synchord conversation the row is, where it is one of Synchord's. */
  sessionId?: string;
  own: boolean;
}

/**
 * What the Background view lists of the Grok process a conversation shares: its live conversations, this one first, only while another is
 * live beside it, and how many of Grok's own sessions are not running. On the
 * user's machine a process had never held two at once, and the dormant ones
 * are the sidebar's and History's already.
 */
export function rosterEntries(rows: readonly ResidentSession[] | undefined, sessionId: string, owners: ReadonlyMap<string, string>): { live: RosterEntry[]; dormant: number } | undefined {
  const live = liveResidents(rows);
  if (live.length < 2) return undefined;
  const entries = live.map((row) => ({ row, sessionId: owners.get(row.id), own: owners.get(row.id) === sessionId }));
  return { live: [...entries.filter((entry) => entry.own), ...entries.filter((entry) => !entry.own)], dormant: (rows?.length ?? 0) - live.length };
}

/**
 * Which Synchord conversation each live Grok session is: nothing the window
 * is sent carries Grok's own ids, but Grok's history says which conversation
 * holds each (`importedSessionId`). Read once for each set of live sessions,
 * and only while there are two.
 */
function useResidentOwners(live: readonly ResidentSession[], connected: boolean): ReadonlyMap<string, string> {
  const key = live.length >= 2 ? live.map((row) => row.id).sort().join(" ") : "";
  const [owners, setOwners] = useState<ReadonlyMap<string, string>>(() => new Map());
  useEffect(() => {
    if (!key || !connected) return;
    let current = true;
    callAgentd<ListNativeSessionsResponse>("nativeHistory.list", { agent: "grok" }).then((listed) => {
      if (current) setOwners(new Map(listed.sessions.flatMap((summary) => summary.importedSessionId ? [[summary.identity.nativeSessionId, summary.importedSessionId] as const] : [])));
    }, () => undefined);
    return () => { current = false; };
  }, [key, connected]);
  return owners;
}

export function ResidentRoster({ rows, sessionId, connected, sessions, placeName, onOpen, onOpenHistory }: {
  rows: readonly ResidentSession[] | undefined;
  sessionId: string;
  connected: boolean;
  /** Synchord's conversations, for the titles and places they carry here. */
  sessions: readonly DurableSession[];
  /** What a folder is called: its project's name where it is one. */
  placeName: (path: string) => string;
  onOpen: (sessionId: string) => void;
  onOpenHistory: () => void;
}) {
  const text = useUiText().background;
  const locale = useLocale();
  const owners = useResidentOwners(liveResidents(rows), connected);
  const roster = rosterEntries(rows, sessionId, owners);
  if (!roster) return null;
  const [before, link, after] = text.residentsDormant(roster.dormant);
  return <section aria-label={text.residents} className="resident-roster">
    <h4>{text.residents}</h4>
    {roster.live.map(({ row, sessionId: owner, own }) => {
      const saved = owner ? sessions.find((item) => item.sessionId === owner) : undefined;
      const title = saved?.title.trim() || row.title || text.residentUntitled;
      const place = saved ? placeName(saved.workspacePath) : row.cwd ? placeName(row.cwd) : undefined;
      const facts = [place, row.model, row.reasoningEffort && choiceText(locale, row.reasoningEffort)].filter(Boolean).join(" · ");
      const working = row.activity !== undefined && AT_WORK.has(row.activity);
      const state = row.activity === IDLE ? text.residentIdle : working ? text.residentWorking : row.activity;
      const said = [own ? text.residentThis : undefined, state].filter(Boolean).join(" · ");
      const body = <>
        <span aria-hidden="true" className={`resident-dot${working ? " is-working" : ""}`} />
        <span className="resident-name"><strong>{title}</strong>{facts && <small>{facts}</small>}</span>
        {said && <em>{said}</em>}
      </>;
      return owner && !own
        ? <button className="resident-row" key={row.id} onClick={() => onOpen(owner)} title={text.residentOpen(title)} type="button">{body}</button>
        : <div className={`resident-row${own ? " is-own" : ""}`} key={row.id}>{body}</div>;
    })}
    {roster.dormant > 0 && <p className="resident-note">{before}<button className="text-button" onClick={onOpenHistory} type="button">{link}</button>{after}</p>}
  </section>;
}
