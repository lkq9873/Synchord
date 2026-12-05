import { useEffect, useMemo, useState } from "react";
import { AgentAvatar } from "./AgentIdentity";
import { ConversationTranscript } from "./ConversationTranscript";
import type { AgentPresentationPreference } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { DurableSession } from "./generated/DurableSession";
import type { ReadSessionEventsParams } from "./generated/ReadSessionEventsParams";
import type { ReadSessionEventsResponse } from "./generated/ReadSessionEventsResponse";
import type { SessionEvent } from "./generated/SessionEvent";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { callAgentd } from "./rpc";
import { chooseAllRows, chooseRows, HISTORY_BATCH_LIMIT } from "./historySelection";
import { conversationTurnsFromEvents, projectRenderedTurns, readAllSessionEvents } from "./sessionHydration";

/** The newest turns shown here; the whole conversation is one press away, in itself. */
const PREVIEW_TURNS = 30;

function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

/**
 * Synchord's own conversations in the History window (a place to manage them, archived ones included): the list in the middle
 * column, the one chosen on the right, read from its record without starting
 * its Agent. Open, archive and delete are the sidebar's own actions.
 */
export function SavedHistoryPane({ sessions, agents, connected, liveState, onOpen, onArchive, onDelete, onClose, onBusy, presentations = [], avatars = {} }: {
  /** What this source lists: every saved conversation, or the archived ones. */
  sessions: readonly DurableSession[];
  agents: readonly AgentDescriptor[];
  connected: boolean;
  /** Whether a conversation is open now, and working. */
  liveState?: (sessionId: string) => "open" | "working" | undefined;
  onOpen: (session: DurableSession) => Promise<unknown> | void;
  onArchive: (session: DurableSession, archived: boolean) => Promise<unknown> | void;
  /** False when the service could not delete it. */
  onDelete: (sessionId: string) => Promise<boolean>;
  onClose: () => void;
  onBusy?: (busy: boolean) => void;
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
}) {
  const text = useUiText(), copy = text.history;
  const locale = useLocale();
  const time = useMemo(() => new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }), [locale]);
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string>();
  const [events, setEvents] = useState<SessionEvent[]>();
  // Turns before the newest, as the service counted them; unknown from one
  // that reads the whole conversation.
  const [omitted, setOmitted] = useState<number>();
  const [reading, setReading] = useState(false);
  const [error, setError] = useState<string>();
  const [asking, setAsking] = useState(false);
  const [acting, setActing] = useState<"opening" | "archiving" | "deleting">();
  const busy = acting !== undefined;
  // Several chosen at once, to archive or delete together.
  const [choosing, setChoosing] = useState(false);
  const [chosen, setChosen] = useState<ReadonlyMap<string, DurableSession>>(new Map());
  const [anchor, setAnchor] = useState<string>();
  const [capped, setCapped] = useState(false);
  const [askingMany, setAskingMany] = useState(false);
  const [batchSaid, setBatchSaid] = useState<{ done: number; failed: string[] }>();
  useEffect(() => { onBusy?.(busy); }, [busy, onBusy]);
  useEffect(() => () => onBusy?.(false), [onBusy]);

  const name = (agent: AgentKind) => agents.find((entry) => entry.id === agent)?.name ?? agent;
  // A conversation with nothing said yet has no title of its own: it read as
  // its folder's name, among others of the same, and comes last.
  const title = (session: DurableSession) => session.title.trim() || text.nativeHistory.emptyConversation;
  const needle = query.trim().toLowerCase();
  const listed = useMemo(() => [...sessions]
    .filter((session) => !needle || `${session.title} ${session.workspacePath} ${agents.find((entry) => entry.id === session.agent)?.name ?? session.agent}`.toLowerCase().includes(needle))
    .sort((a, b) => Number(!a.title.trim()) - Number(!b.title.trim()) || b.updatedAtUnixMs - a.updatedAtUnixMs), [sessions, needle, agents]);
  // One that left this list (deleted, or moved out of Archived) is no longer shown.
  const selected = sessions.find((session) => session.sessionId === selectedId);

  useEffect(() => {
    if (!selectedId || !connected) return;
    let stale = false;
    setEvents(undefined); setOmitted(undefined); setError(undefined); setReading(true);
    // Only the newest turns are read (Codex's indexed windows): a
    // long record is not decoded whole to show its end. The first page says
    // how many came before; later pages hold what follows.
    let before: number | undefined;
    void readAllSessionEvents(selectedId, async (afterSeq) => {
      const page = await callAgentd<ReadSessionEventsResponse>("session.events", { sessionId: selectedId, afterSeq, latestTurns: PREVIEW_TURNS } satisfies ReadSessionEventsParams);
      if (afterSeq === 0) before = page.earlierTurnsOmitted;
      return page;
    })
      .then((read) => { if (!stale) { setEvents(read); setOmitted(before); } })
      .catch(() => { if (!stale) setError(copy.readFailed); })
      .finally(() => { if (!stale) setReading(false); });
    return () => { stale = true; };
  }, [selectedId, connected, copy.readFailed]);
  const all = useMemo(() => events ? projectRenderedTurns(conversationTurnsFromEvents(events), events) : [], [events]);
  const turns = all.slice(-PREVIEW_TURNS);

  function select(session: DurableSession) {
    setSelectedId(session.sessionId); setAsking(false); setError(undefined);
  }
  const keyOf = (session: DurableSession) => session.sessionId;
  function toggleChoosing() {
    setChoosing((current) => !current);
    setChosen(new Map()); setAnchor(undefined); setCapped(false); setAskingMany(false); setBatchSaid(undefined); setAsking(false);
  }
  function choose(session: DurableSession, run: boolean) {
    const next = chooseRows(chosen, listed, keyOf, session, anchor, run);
    setCapped(!next);
    if (next) { setChosen(next); setAnchor(session.sessionId); }
    setAskingMany(false); setBatchSaid(undefined);
  }
  /** One after another, as the sidebar's own actions; what failed stays chosen. */
  async function actOnChosen(kind: "archiving" | "deleting", act: (session: DurableSession) => Promise<boolean>) {
    if (busy || chosen.size === 0) return;
    setActing(kind); setBatchSaid(undefined);
    const failed = new Map<string, DurableSession>();
    let done = 0;
    try {
      for (const session of chosen.values()) {
        if (await act(session).catch(() => false)) done += 1;
        else failed.set(session.sessionId, session);
      }
    } finally {
      setChosen(failed); setAskingMany(false); setActing(undefined);
      setBatchSaid({ done, failed: [...failed.values()].map(title) });
    }
  }
  const chosenAll = [...chosen.values()];
  const allArchived = chosenAll.length > 0 && chosenAll.every((session) => session.archived);
  const workingChosen = chosenAll.filter((session) => liveState?.(session.sessionId) === "working").length;
  async function open(session: DurableSession) {
    if (busy) return;
    setActing("opening");
    try { await onOpen(session); onClose(); } finally { setActing(undefined); }
  }
  async function archive(session: DurableSession) {
    if (busy) return;
    setActing("archiving");
    try { await onArchive(session, !session.archived); } finally { setActing(undefined); }
  }
  async function remove(session: DurableSession) {
    if (busy) return;
    setActing("deleting"); setError(undefined);
    try {
      if (await onDelete(session.sessionId)) setAsking(false);
      else setError(copy.deleteFailed);
    } finally { setActing(undefined); }
  }

  const live = selected ? liveState?.(selected.sessionId) : undefined;
  return <>
    <aside>
      <div className="native-history-toolbar">
        <input aria-label={copy.search} placeholder={copy.search} value={query} onChange={(event) => setQuery(event.target.value)} />
        <button className="button ghost compact history-choose" type="button" aria-pressed={choosing} disabled={busy || (!choosing && listed.length === 0)} onClick={toggleChoosing}>{choosing ? copy.chooseDone : copy.choose}</button>
      </div>
      <div className={`native-history-list${choosing ? " is-choosing" : ""}`}>
        {listed.map((session) => {
          const working = liveState?.(session.sessionId) === "working";
          return <button type="button" key={session.sessionId} aria-pressed={choosing ? chosen.has(session.sessionId) : session.sessionId === selectedId} disabled={busy}
            onClick={(event) => { if (choosing) choose(session, event.shiftKey); else select(session); }}>
            <strong className="history-row-title">{choosing && <i aria-hidden="true" className="history-check" />}<AgentAvatar agent={session.agent} size={16} presentation={presentations.find((item) => item.agent === session.agent)} bitmapSrc={avatars[session.agent]} /><span>{title(session)}</span></strong>
            <small>{folderName(session.workspacePath)} · {time.format(session.updatedAtUnixMs)}</small>
            <small>{working ? copy.working : session.archived ? copy.archived : ""}</small>
          </button>;
        })}
        {listed.length === 0 && <p>{copy.empty}</p>}
      </div>
    </aside>
    <section className="native-history-preview">
      {choosing ? <div className="history-batch">
        <header><div><h3>{copy.chosenCount(chosen.size)}</h3><p>{copy.chooseHint}</p></div>
          <button className="button ghost compact" type="button" disabled={busy || listed.length === 0} onClick={() => { const all = chooseAllRows(listed, keyOf); setChosen(all); setCapped(listed.length > all.size); setAskingMany(false); setBatchSaid(undefined); }}>{copy.chooseAll}</button>
          <button className="button ghost compact" type="button" disabled={busy || chosen.size === 0} onClick={() => { setChosen(new Map()); setCapped(false); setAskingMany(false); setBatchSaid(undefined); }}>{copy.chooseNone}</button>
        </header>
        {capped && <p className="native-history-note" role="status">{copy.chooseLimit(HISTORY_BATCH_LIMIT)}</p>}
        <div className="history-batch-actions">
          <button className="button secondary" type="button" disabled={!connected || busy || chosen.size === 0}
            onClick={() => void actOnChosen("archiving", async (session) => { await onArchive(session, !allArchived); return true; })}>{allArchived ? copy.unarchiveChosen(chosen.size) : copy.archiveChosen(chosen.size)}</button>
          <button className="button danger" type="button" aria-expanded={askingMany} disabled={!connected || busy || chosen.size === 0} onClick={() => setAskingMany((current) => !current)}>{copy.deleteChosen(chosen.size)}</button>
        </div>
        {askingMany && chosen.size > 0 && <div className="native-history-removal" role="alertdialog" aria-label={copy.deleteChosenTitle(chosen.size)}>
          <strong>{copy.deleteChosenTitle(chosen.size)}</strong>
          <p>{copy.deleteChosenBody}</p>
          {chosenAll.some((session) => session.nativeOrigin) && <p>{copy.chosenNative}</p>}
          {workingChosen > 0 && <p role="alert">{copy.chosenWorking(workingChosen)}</p>}
          <div className="native-history-removal-actions">
            <button className="button danger compact" type="button" disabled={busy} onClick={() => void actOnChosen("deleting", (session) => onDelete(session.sessionId))}>{acting === "deleting" ? copy.deleting : text.workbench.deletePermanently}</button>
            <button className="button ghost compact" type="button" disabled={busy} onClick={() => setAskingMany(false)}>{text.common.cancel}</button>
          </div>
        </div>}
        {batchSaid && <p className="native-history-note native-history-said" role="status"><span>{copy.chosenDone(batchSaid.done)}</span>
          {batchSaid.failed.length > 0 && <span>{copy.chosenFailed}</span>}{batchSaid.failed.map((name, index) => <span key={`${index}:${name}`}>{name}</span>)}</p>}
        {chosen.size > 0 && <ul className="history-batch-list">{chosenAll.map((session) => <li key={session.sessionId}>{title(session)}</li>)}</ul>}
      </div> : selected ? <>
        <header><div><h3 title={title(selected)}>{title(selected)}</h3>
          <p>{[name(selected.agent), folderName(selected.workspacePath), time.format(selected.updatedAtUnixMs), live === "working" ? copy.working : undefined, selected.archived ? copy.archived : undefined].filter(Boolean).join(" · ")}</p></div>
          <button className="button primary" type="button" disabled={!connected || busy} onClick={() => void open(selected)}>{acting === "opening" ? copy.opening : copy.open}</button>
          <button className="button secondary" type="button" disabled={!connected || busy} onClick={() => void archive(selected)}>{selected.archived ? copy.unarchive : copy.archive}</button>
          <button className="icon-button native-history-remove" type="button" aria-label={copy.delete} title={copy.delete} aria-expanded={asking} disabled={!connected || busy} onClick={() => { setError(undefined); setAsking((current) => !current); }}><Icon name="trash" size={16} /></button>
        </header>
        {asking && <div className="native-history-removal" role="alertdialog" aria-label={copy.delete}>
          <strong>{copy.deleteTitle}</strong>
          <p>{text.workbench.deleteSessionBody(title(selected))}</p>
          {selected.nativeOrigin && <p>{text.nativeHistory.nativeRemains}</p>}
          {live === "working" && <p role="alert">{copy.deleteWorking}</p>}
          <div className="native-history-removal-actions">
            <button className="button danger compact" type="button" disabled={busy} onClick={() => void remove(selected)}>{acting === "deleting" ? copy.deleting : text.workbench.deletePermanently}</button>
            <button className="button ghost compact" type="button" disabled={busy} onClick={() => setAsking(false)}>{text.common.cancel}</button>
          </div>
        </div>}
        {reading && <p role="status">{copy.reading}</p>}
        {error && <p className="native-history-error" role="status">{error}</p>}
        {events && (omitted ?? 0) + all.length - turns.length > 0 && <p className="native-history-note">{copy.earlier((omitted ?? 0) + all.length - turns.length)}</p>}
        {events && <div className="conversation native-history-transcript">
          <ConversationTranscript historical agentName={name(selected.agent)} avatar={<AgentAvatar agent={selected.agent} size={22} presentation={presentations.find((item) => item.agent === selected.agent)} bitmapSrc={avatars[selected.agent]} />}
            turns={turns} workspacePath={selected.workspacePath} onOpenReference={() => setError(copy.openForFiles)}
            onCopy={(_key, value) => { void navigator.clipboard.writeText(value).catch(() => setError(text.nativeHistory.copyFailed)); }} onCheckHealth={() => undefined} />
          {turns.length === 0 && <p>{copy.noMessages}</p>}
        </div>}
      </> : <p>{copy.select}</p>}
    </section>
  </>;
}
