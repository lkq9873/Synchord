import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AgentAvatar } from "./AgentIdentity";
import { ConversationTranscript } from "./ConversationTranscript";
import { EARLIER_OMITTED, nativeHistoryText } from "./agentdText";
import type { AgentEnvironment } from "./desktopHostContract";
import type { AgentPresentationPreference } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { DeleteNativeSessionParams } from "./generated/DeleteNativeSessionParams";
import type { DeleteNativeSessionResponse } from "./generated/DeleteNativeSessionResponse";
import type { DeleteNativeSessionsParams } from "./generated/DeleteNativeSessionsParams";
import type { DeleteNativeSessionsResponse } from "./generated/DeleteNativeSessionsResponse";
import type { DurableSession } from "./generated/DurableSession";
import type { ImportNativeSessionResponse } from "./generated/ImportNativeSessionResponse";
import type { NativeHistoryDeletionOffer } from "./generated/NativeHistoryDeletionOffer";
import type { NativeHistoryOffer } from "./generated/NativeHistoryOffer";
import type { NativeHistorySourceOffer } from "./generated/NativeHistorySourceOffer";
import type { NativeSessionIdentity } from "./generated/NativeSessionIdentity";
import type { NativeSessionSummary } from "./generated/NativeSessionSummary";
import type { ReadNativeSessionResponse } from "./generated/ReadNativeSessionResponse";
import { useLocale, useUiText } from "./locale";
import { NativeHistoryRemoval } from "./NativeHistoryRemoval";
import type { HistoryStore } from "./historySides";
import { agentWorkspacePath, callAgentd, pickWorkspacePath } from "./rpc";
import { serviceMessage } from "./serviceText";
import { conversationTurnsFromEvents, projectRenderedTurns } from "./sessionHydration";
import { catalogKey, mergedPage, nativeHistoryKey, type NativeHistoryPage } from "./useNativeHistory";
import { Icon } from "./Icon";
import { chooseAllRows, chooseRows, HISTORY_BATCH_LIMIT } from "./historySelection";

function historyTime(value: string | undefined, formatter: Intl.DateTimeFormat) {
  if (!value) return undefined;
  const unix = /^Unix\s+(\d+)$/.exec(value);
  const date = new Date(unix ? Number(unix[1]) * 1000 : value);
  return Number.isFinite(date.getTime()) ? formatter.format(date) : value;
}

/** What an older service, which says nothing, offers: preview and continue. */
function offerFor(offers: readonly NativeHistoryOffer[], agent: AgentKind): NativeHistoryOffer {
  return offers.find((offer) => offer.agent === agent) ?? { agent, search: false, preview: true, resume: true };
}

/**
 * What one of an Agent's stores offers: its own continue and removal, with
 * the Agent's search and preview. Antigravity's server conversations are
 * continued in place and deleted; its CLI's are copied and are not.
 */
export function sourceOffer(offer: NativeHistoryOffer, source: NativeHistorySourceOffer | undefined): NativeHistoryOffer & { hiddenDeletion?: NativeHistoryDeletionOffer } {
  return source ? { ...offer, resume: source.resume, copyToContinue: source.copyToContinue, importReadOnly: source.importReadOnly,
    deletion: source.deletion, deletionUnavailableReason: source.deletionUnavailableReason, ...(source.hiddenDeletion ? { hiddenDeletion: source.hiddenDeletion } : {}) } : offer;
}

/**
 * A conversation with nothing said in it yet: its Agent titles it with its
 * ID (Muse Code, Grok Build, Antigravity and Claude Code do), which said
 * nothing of it in the list (the person's audit of History).
 */
export function untitledHistory(session: NativeSessionSummary): boolean {
  const id = session.identity.nativeSessionId;
  return session.title === id || session.title === id.replace(/^(desktop|remote):/, "");
}

/**
 * Whether a side's list holds a desktop app's conversations: Claude Code's
 * and Codex's own catalogs do (Codex's desktop keeps a WSL project's in
 * WSL's own home since its update of 2026-11-20), and so does a list with a
 * desktop store -- the Windows user's, or Antigravity's desktop connected to
 * WSL (`remote`).
 */
export function fromDesktopApp(agent: AgentKind, stores: readonly HistoryStore[] | undefined): boolean {
  return agent === "claude" || agent === "codex" || Boolean(stores?.some((store) => ["desktop", "remote"].includes(store.storeId ?? store.id)));
}

/** How long typing rests before the service is asked to search. */
const SEARCH_PAUSE_MS = 300;

/**
 * One Agent's own history in the History window: its conversations in the
 * middle column, the one chosen on the right. The window picks the Agent and
 * gives this a fresh instance for each (`key`), so nothing of one Agent's
 * selection is shown under another's name.
 */
export function NativeHistoryPane({ agent, stores, side, agents, pages, connected, offers = [], onLoad, onClose, onContinue, openState, onCloseOpen, onBusy, presentations = [], avatars = {} }: {
  agent: AgentKind;
  /** The stores of the list shown, one side's of the Agent, as one list; its whole history otherwise. */
  stores?: readonly HistoryStore[];
  /** The side the list is of, where the Agent has one list for each. */
  side?: AgentEnvironment;
  agents: AgentDescriptor[];
  /** By `catalogKey`: an Agent's, or one of its sources'. */
  pages: Partial<Record<string, NativeHistoryPage>>;
  connected: boolean;
  /** What the service offers per Agent beyond its catalog. */
  offers?: readonly NativeHistoryOffer[];
  onLoad: (agent: AgentKind, cursor?: string, query?: string, sourceId?: string, includeHidden?: boolean) => Promise<void>;
  onClose: () => void;
  /** `copied`: the service continued it as a copy of its own, the original left as it was. */
  onContinue: (session: DurableSession, copied: boolean) => Promise<void>;
  /** Whether a conversation saved here is open now, and working. */
  openState?: (sessionId: string) => "open" | "working" | undefined;
  /** Closes a conversation open here, before its Agent's own copy is deleted. */
  onCloseOpen?: (sessionId: string) => Promise<void>;
  /** Something is under way that the window must not be closed or switched over. */
  onBusy?: (busy: boolean) => void;
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
}) {
  const text = useUiText(), copy = text.nativeHistory;
  const locale = useLocale();
  const timeFormat = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" });
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<NativeSessionSummary>();
  const [read, setRead] = useState<ReadNativeSessionResponse>();
  const [reading, setReading] = useState(false);
  const [continuing, setContinuing] = useState(false);
  // A copy made before its original grew: opened
  // as it is, or the original copied again from where it is now.
  const [stale, setStale] = useState<DurableSession>();
  // Deleting from the Agent's own history: asked once more, then under way.
  const [removal, setRemoval] = useState<"asking" | "running">();
  const [removed, setRemoved] = useState<string[]>();
  const [error, setError] = useState<string>();
  // A conversation whose read failed, while the list is read again to see
  // whether it is still there; `before` is the page it was listed on.
  const [vanishing, setVanishing] = useState<{ identity: NativeSessionIdentity; before?: NativeHistoryPage }>();
  // Where a copy of another desktop app's conversation continues: the folder
  // it worked in, converted for the Agents, or one the person chose.
  const [destination, setDestination] = useState<{ path?: string; unmapped?: string }>();
  const openReference = useCallback(() => setError(copy.continueForFiles), [copy.continueForFiles]);
  const serial = useRef(0);
  // Several chosen at once and deleted in one request (`nativeHistory.deleteMany`): one Agent's one store, as this pane always is.
  const [choosing, setChoosing] = useState(false);
  const [chosen, setChosen] = useState<ReadonlyMap<string, NativeSessionSummary>>(new Map());
  const [anchor, setAnchor] = useState<string>();
  const [capped, setCapped] = useState(false);
  const [batch, setBatch] = useState<"asking" | "running">();
  const [batchSaid, setBatchSaid] = useState<{ done: number; failed: string[]; notes: string[] }>();
  const [closedElsewhereMany, setClosedElsewhereMany] = useState(false);
  // What the plain list leaves out, shown on request (Claude Code's):
  // conversations a program started, and ones its desktop app deleted.
  const [showHidden, setShowHidden] = useState(false);
  const busy = continuing || removal === "running" || batch === "running";
  useEffect(() => { onBusy?.(busy); }, [busy, onBusy]);
  useEffect(() => () => { serial.current++; onBusy?.(false); }, [onBusy]);
  useEffect(() => {
    if (!connected) { serial.current++; setReading(false); setRead(undefined); }
  }, [connected]);
  // A list of one store is that store's; several are shown as one (Antigravity's).
  const source = stores?.length === 1 ? stores[0] : undefined;
  const listed: readonly (HistoryStore | undefined)[] = stores?.length ? stores : [undefined];
  const storePages = listed.map((store) => pages[catalogKey(agent, store?.id)]);
  // A pane's stores do not change: another list is another pane (`key`).
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const page = useMemo(() => mergedPage(storePages), storePages);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const rowStores = useMemo(() => new Map(listed.flatMap((store, at) => (storePages[at]?.sessions ?? []).map((row) => [nativeHistoryKey(row.identity), store] as const))), storePages);
  const agentOffer = offerFor(offers, agent);
  const offer = sourceOffer(agentOffer, source);
  /** The store a row was listed from: its service reads, continues and deletes it, and its folders are that side's. */
  const storeOfRow = (session: NativeSessionSummary) => rowStores.get(nativeHistoryKey(session.identity)) ?? source;
  const rpcTo = <T,>(store: HistoryStore | undefined, method: string, params: unknown): Promise<T> => store?.serviceId ? callAgentd<T>(method, params, store.serviceId) : callAgentd<T>(method, params);
  const rpc = <T,>(session: NativeSessionSummary, method: string, params: unknown): Promise<T> => rpcTo<T>(storeOfRow(session), method, params);
  /** What the row's own store offers: a row says which store it is from, on the store's side. */
  const offerOf = (session: NativeSessionSummary) => {
    const store = storeOfRow(session);
    return sourceOffer(agentOffer, (agentOffer.sources as HistoryStore[] | undefined)?.find((entry) => entry.serviceId === store?.serviceId && (entry.storeId ?? entry.id) === session.sourceId) ?? store);
  };
  const searched = query.trim() || undefined;
  /** The list read again from its start, hidden conversations included while they are shown. */
  const loadList = (search?: string, hidden = showHidden) => Promise.all(listed.map((store) => hidden ? onLoad(agent, undefined, search, store?.id, true) : onLoad(agent, undefined, search, store?.id)));
  const loadMore = () => Promise.all(listed.map((store, at) => {
    const from = storePages[at];
    if (!from?.nextCursor) return undefined;
    return from.includeHidden ? onLoad(agent, from.nextCursor, from.query, store?.id, true) : onLoad(agent, from.nextCursor, from.query, store?.id);
  }));
  // The service searches the whole catalog, text the list does not show
  // included; what it found is shown as it answered.
  useEffect(() => {
    if (!offer.search || !connected || (page?.query === searched && Boolean(page?.includeHidden) === showHidden)) return;
    const timer = setTimeout(() => { void loadList(searched); }, SEARCH_PAUSE_MS);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the list's stores are this pane's
  }, [agent, offer.search, connected, page?.query, page?.includeHidden, searched, showHidden, onLoad]);
  const found = offer.search ? page?.sessions ?? []
    : (page?.sessions ?? []).filter((session) => `${session.title} ${session.workspacePath ?? ""} ${session.identity.nativeSessionId}`.toLowerCase().includes(query.toLowerCase()));
  // Conversations with nothing said yet come last, named as such.
  const filtered = [...found.filter((session) => !untitledHistory(session)), ...found.filter(untitledHistory)];
  const titleOf = (session: NativeSessionSummary) => untitledHistory(session) ? copy.emptyConversation : session.title;
  const selectedOffer = selected ? offerOf(selected) : undefined;
  /** How a conversation is deleted: as its store's are, or a hidden one of a store that keeps the rest. */
  // A hidden row of a store that deletes nothing else goes only once its own app has deleted it: a
  // program's conversation there may be the other side's Synchord's, and the service refuses it.
  const deletionOf = (session: NativeSessionSummary) => { const own = offerOf(session); return own.deletion ?? (session.hiddenReason === "gone_from_desktop" ? own.hiddenDeletion : undefined); };
  const selectedDeletion = selected ? deletionOf(selected) : undefined;
  const storeDeletion = listed.map((store) => { const own = sourceOffer(agentOffer, store); return own.deletion ?? (showHidden ? own.hiddenDeletion : undefined); }).find(Boolean);
  const choosable = filtered.filter((session) => Boolean(deletionOf(session)));
  // An Agent that continues without its whole transcript: from what could be
  // read, or from the summary when nothing could.
  const withoutHistory = Boolean(selectedOffer?.resume && selectedOffer.resumeWithoutHistory);
  const unreadable = withoutHistory && !reading && !read && Boolean(error);
  // A retired route (Antigravity's CLI): its conversations are read and kept
  // here as history, never continued. A partial transcript keeps its title
  // and origin only, which the service decides; nothing is invented here.
  const readOnly = Boolean(selectedOffer && !selectedOffer.resume && selectedOffer.importReadOnly);
  const saved = Boolean(read?.session.importedSessionId ?? selected?.importedSessionId);
  // An Agent whose own conversation cannot be continued in place, and can be
  // as a copy: a new conversation of Synchord's with the history so far, the
  // original left as it is (Antigravity's CLI conversations).
  const copies = Boolean(selectedOffer?.copyToContinue);
  // Recorded by another desktop app (Codex's, on Windows): its folder is that
  // app's, and the copy needs one the Agents can use.
  const foreign = Boolean(selected && !selected.workspacePath && selected.sourceWorkspacePath);
  const copyWorkspace = read?.session.workspacePath ?? (foreign ? destination?.path : undefined);
  const copyRefused = selected?.copyToContinueUnavailableReason ?? read?.session.copyToContinueUnavailableReason;
  const savedId = read?.session.importedSessionId ?? selected?.importedSessionId;
  const openHere = savedId ? openState?.(savedId) : undefined;
  async function select(session: NativeSessionSummary) {
    const current = ++serial.current;
    setSelected(session); setRead(undefined); setError(undefined); setRemoval(undefined); setRemoved(undefined); setDestination(undefined); setVanishing(undefined); setStale(undefined);
    if (!session.workspacePath && session.sourceWorkspacePath && offerOf(session).copyToContinue) {
      const rowSide = storeOfRow(session)?.side;
      void (rowSide ? agentWorkspacePath(session.sourceWorkspacePath, rowSide) : agentWorkspacePath(session.sourceWorkspacePath)).then((mapped) => {
        if (current === serial.current) setDestination(mapped.ok ? { path: mapped.path } : { unmapped: mapped.message });
      });
    }
    // An Agent whose transcripts cannot be read yet is shown by its summary.
    if (!offerOf(session).preview) { setReading(false); return; }
    setReading(true);
    try {
      const response = await rpc<ReadNativeSessionResponse>(session, "nativeHistory.read", { identity: session.identity });
      if (current !== serial.current) return;
      if (nativeHistoryKey(response.session.identity) !== nativeHistoryKey(session.identity)) throw new Error(copy.wrongIdentity);
      setRead(response);
    } catch (error) {
      if (current !== serial.current) return;
      setError(error instanceof Error ? error.message : copy.failed);
      // Gone from the Agent since it was listed? The list is read again to see.
      setVanishing({ identity: session.identity, before: page });
      void loadList(offer.search ? searched : undefined);
    }
    finally { if (current === serial.current) setReading(false); }
  }
  // The list read again after a failed read: a conversation no longer in it
  // is let go with a word, rather than left open on nothing (Codex desktop
  // threads went within the hour). One still listed keeps its
  // error; a search, or a list that could not be read, cannot tell.
  useEffect(() => {
    if (!vanishing || !page || page === vanishing.before || page.loading) return;
    setVanishing(undefined);
    if (page.error || page.query || page.sessions.some((session) => nativeHistoryKey(session.identity) === nativeHistoryKey(vanishing.identity))) return;
    serial.current++;
    setSelected(undefined); setRead(undefined); setError(undefined); setRemoval(undefined);
    setRemoved([copy.gone(agents.find((entry) => entry.id === vanishing.identity.agent)?.name ?? vanishing.identity.agent)]);
  }, [page, vanishing, agents, copy]);
  async function continueSession(asCopy = false, again = false) {
    const identity = read?.session.identity ?? (selectedOffer && (!selectedOffer.preview || unreadable) ? selected?.identity : undefined);
    if (!identity || !selected || continuing) return;
    const current = serial.current;
    setContinuing(true); setError(undefined);
    try {
      // Recorded by another desktop app: the folder the Agents can use goes
      // with a copy and with a read-only save alike (Antigravity's).
      const result = await rpc<ImportNativeSessionResponse>(selected, asCopy ? "nativeHistory.continue" : "nativeHistory.import",
        { identity, ...(foreign && copyWorkspace ? { workspacePath: copyWorkspace } : {}), ...(again ? { copyAgain: true } : {}) });
      if (serial.current !== current) return;
      // The copy made before is older than its original: the person chooses.
      if (result.alreadyImported && result.sourceNewer) { setStale(result.session); return; }
      setStale(undefined);
      // Said of a copy made now; one made before opens as itself.
      await onContinue(result.session, Boolean(result.copiedToContinue && !result.alreadyImported));
      onClose();
    } catch (cause) { if (serial.current === current) setError(said(cause)); }
    finally { setContinuing(false); }
  }
  async function openStale() {
    if (!stale || continuing) return;
    setContinuing(true); setError(undefined);
    try { await onContinue(stale, false); onClose(); }
    catch (cause) { setError(said(cause)); }
    finally { setContinuing(false); }
  }
  /** Another folder for a copy to continue in, from the folder picker. */
  async function chooseFolder() {
    const current = serial.current;
    try {
      const rowSide = selected && storeOfRow(selected)?.side;
      const picked = await (rowSide ? pickWorkspacePath(undefined, rowSide) : pickWorkspacePath());
      if (picked && current === serial.current) setDestination({ path: picked });
    } catch (cause) { if (current === serial.current) setError(cause instanceof Error ? cause.message : copy.failed); }
  }
  /** What the service said, without the host's wrapping, in the reader's language. */
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));
  async function remove(nativeClientsClosed: boolean) {
    const deletion = selectedDeletion;
    if (!selected || !deletion || removal === "running") return;
    const current = serial.current, name = agents.find((entry) => entry.id === selected.identity.agent)?.name ?? selected.identity.agent;
    setRemoval("running"); setError(undefined);
    try {
      if (deletion.requiresClosedHere && savedId && openHere === "open") await onCloseOpen?.(savedId);
      const result = await rpc<DeleteNativeSessionResponse>(selected, "nativeHistory.delete",
        { identity: selected.identity, ...(deletion.requiresNativeClientsClosed ? { nativeClientsClosed } : {}) } satisfies DeleteNativeSessionParams);
      // Whatever went, the list is read again: it says what is left.
      void loadList(offer.search ? searched : undefined);
      if (serial.current !== current) return;
      const warnings = (result.warnings ?? []).map((line) => serviceMessage(locale, line));
      if (!result.success) { setError([copy.removal.partial, ...warnings].join(" ")); return; }
      serial.current++;
      setSelected(undefined); setRead(undefined);
      setRemoved([(deletion.operation === "archive" ? copy.removal.archived : copy.removal.deleted)(name), ...(savedId ? [copy.removal.savedKept] : []), ...warnings]);
    } catch (cause) { if (serial.current === current) setError(said(cause)); }
    finally { setRemoval(undefined); }
  }
  const keyOf = (session: NativeSessionSummary) => nativeHistoryKey(session.identity);
  function toggleChoosing() {
    serial.current++;
    setChoosing((current) => !current);
    setSelected(undefined); setRead(undefined); setError(undefined); setRemoval(undefined); setRemoved(undefined);
    setChosen(new Map()); setAnchor(undefined); setCapped(false); setBatch(undefined); setBatchSaid(undefined); setClosedElsewhereMany(false);
  }
  function choose(session: NativeSessionSummary, run: boolean) {
    const next = chooseRows(chosen, choosable, keyOf, session, anchor, run);
    setCapped(!next);
    if (next) { setChosen(next); setAnchor(keyOf(session)); }
    if (batch !== "running") setBatch(undefined);
    setBatchSaid(undefined);
  }
  const chosenRows = [...chosen.values()];
  const savedOpen = (session: NativeSessionSummary) => session.importedSessionId ? openState?.(session.importedSessionId) : undefined;
  const chosenWorking = chosenRows.some((session) => savedOpen(session) === "working");
  const chosenHeld = chosenRows.filter((session) => session.busy).length;
  async function removeChosen() {
    const deletion = storeDeletion;
    if (!deletion || batch === "running" || chosenRows.length === 0) return;
    setBatch("running"); setBatchSaid(undefined);
    try {
      // Those saved here and open are closed first, as one alone is.
      if (deletion.requiresClosedHere) {
        for (const session of chosenRows) if (session.importedSessionId && savedOpen(session) === "open") await onCloseOpen?.(session.importedSessionId);
      }
      // One request a store: a batch is of one store, as the service requires.
      const byStore = new Map<HistoryStore | undefined, NativeSessionSummary[]>();
      for (const session of chosenRows) byStore.set(storeOfRow(session), [...(byStore.get(storeOfRow(session)) ?? []), session]);
      const outcomes: DeleteNativeSessionsResponse["results"] = [];
      for (const [store, rows] of byStore) {
        const answer = await rpcTo<DeleteNativeSessionsResponse>(store, "nativeHistory.deleteMany", {
          identities: rows.map((session) => session.identity),
          ...(deletion.requiresNativeClientsClosed ? { nativeClientsClosed: closedElsewhereMany } : {}),
        } satisfies DeleteNativeSessionsParams);
        outcomes.push(...answer.results);
      }
      // Whatever went, the list is read again: it says what is left.
      void loadList(offer.search ? searched : undefined);
      const left = new Map<string, NativeSessionSummary>();
      const failed: string[] = [], notes = new Set<string>();
      let done = 0;
      for (const outcome of outcomes) {
        const row = chosen.get(nativeHistoryKey(outcome.identity));
        const name = row ? titleOf(row) : outcome.identity.nativeSessionId;
        const warnings = outcome.status === "response" ? (outcome.response.warnings ?? []).map((line) => serviceMessage(locale, line)) : [];
        // A refusal, or a deletion that left part behind, stays chosen and says why.
        if (outcome.status === "refused" || !outcome.response.success) {
          failed.push(`${name}: ${outcome.status === "refused" ? serviceMessage(locale, outcome.reason) : [copy.removal.partial, ...warnings].join(" ")}`);
          if (row) left.set(keyOf(row), row);
        } else {
          done += 1;
          for (const warning of warnings) notes.add(warning);
        }
      }
      setChosen(left);
      setBatchSaid({ done, failed, notes: [...notes] });
    } catch (cause) {
      setBatchSaid({ done: 0, failed: [said(cause)], notes: [] });
    } finally {
      setBatch(undefined); setClosedElsewhereMany(false);
    }
  }
  const displayAgent = agents.find((entry) => entry.id === selected?.identity.agent);
  const displayName = displayAgent?.name ?? selected?.identity.agent ?? "";
  const removalLabel = selectedDeletion?.operation === "archive" ? copy.removal.archive(displayName) : copy.removal.delete(displayName);
  const turns = read ? projectRenderedTurns(conversationTurnsFromEvents(read.events), read.events) : [];
  return <>
        <aside>
          <div className="native-history-toolbar">
            <input aria-label={copy.search} placeholder={copy.search} value={query} onChange={(event) => setQuery(event.target.value)} />
            <button aria-label={page?.loading ? copy.loading : copy.refresh} className="icon-button small native-history-refresh" title={page?.loading ? copy.loading : copy.refresh} type="button" disabled={!connected || page?.loading || busy} onClick={() => { void loadList(offer.search ? searched : undefined); }}><Icon name="reload" size={14} /></button>
            {storeDeletion && <button className="button ghost compact history-choose" type="button" aria-pressed={choosing} disabled={busy || (!choosing && choosable.length === 0)} onClick={toggleChoosing}>{choosing ? text.history.chooseDone : text.history.choose}</button>}
          </div>
          {side && <p className="native-history-source">{fromDesktopApp(agent, stores) ? copy.sourceLineDesktop : copy.sourceLine}</p>}
          {agentOffer.hiddenRows && <label className="native-history-hidden" title={copy.showHiddenHelp}>
            <span>{copy.showHidden}</span>
            <input checked={showHidden} className="team-switch" disabled={!connected || busy} role="switch" type="checkbox"
              onChange={(event) => { const next = event.target.checked; if (choosing) toggleChoosing(); setShowHidden(next); void loadList(offer.search ? searched : undefined, next); }} />
          </label>}
          {page?.error && <p className="native-history-error" role="status">{copy.failed}<br />{serviceMessage(locale, page.error)}</p>}
          {page?.notes?.map((note) => <p className="native-history-note" key={note}>{serviceMessage(locale, note)}</p>)}
          {/* What this store is not: the desktop app's cloud conversations. */}
          {agent === "codex" && source?.id === "desktop" && <p className="native-history-note">{copy.desktopLocalOnly}</p>}
          {!connected && <p>{copy.offline}</p>}
          <div className={`native-history-list${choosing ? " is-choosing" : ""}`}>
            {filtered.map((session) => <button type="button" key={nativeHistoryKey(session.identity)} aria-pressed={choosing ? chosen.has(keyOf(session)) : selected && nativeHistoryKey(selected.identity) === nativeHistoryKey(session.identity)} disabled={!connected || busy || (choosing && !deletionOf(session))}
              onClick={(event) => { if (choosing) choose(session, event.shiftKey); else void select(session); }}>
              <strong>{choosing && <i aria-hidden="true" className="history-check" />}{titleOf(session)}{session.hiddenReason && <span className="native-history-tag">{copy.hiddenReasons[session.hiddenReason]}</span>}</strong>{session.snippet && <span className="native-history-snippet">{session.snippet}</span>}<small>{session.sourceName && (!source || (session.sourceId !== undefined && session.sourceId !== (source.storeId ?? source.id))) ? `${copy.rowSources[session.sourceId ?? ""] ?? session.sourceName} · ` : ""}{session.workspacePath ?? session.sourceWorkspacePath ?? copy.workspaceUnknown}</small>
              <small>{session.importedSessionId ? copy.alreadySaved : session.busy ? copy.busy : [session.archived ? copy.archivedRow : undefined, historyTime(session.updatedAt, timeFormat)].filter(Boolean).join(" · ")}</small>
            </button>)}
            {!page?.loading && !page?.error && filtered.length === 0 && <p>{copy.empty}</p>}
            {page?.nextCursor && <button className="text-button" type="button" disabled={!connected || page.loading || busy} onClick={() => { void loadMore(); }}>{copy.more}</button>}
          </div>
        </aside>
        <section className="native-history-preview">
          {choosing && storeDeletion ? <div className="history-batch">
            <header><div><h3>{text.history.chosenCount(chosen.size)}</h3><p>{text.history.chooseHint}</p></div>
              <button className="button ghost compact" type="button" disabled={busy || choosable.length === 0} onClick={() => { const all = chooseAllRows(choosable, keyOf); setChosen(all); setCapped(choosable.length > all.size); setBatch(undefined); setBatchSaid(undefined); }}>{text.history.chooseAll}</button>
              <button className="button ghost compact" type="button" disabled={busy || chosen.size === 0} onClick={() => { setChosen(new Map()); setCapped(false); setBatch(undefined); setBatchSaid(undefined); }}>{text.history.chooseNone}</button>
            </header>
            {capped && <p className="native-history-note" role="status">{text.history.chooseLimit(HISTORY_BATCH_LIMIT)}</p>}
            <div className="history-batch-actions">
              <button className="button danger" type="button" aria-expanded={batch !== undefined} disabled={!connected || busy || chosen.size === 0} onClick={() => setBatch((current) => current ? undefined : "asking")}>{text.history.deleteChosen(chosen.size)}</button>
            </div>
            {batch && chosen.size > 0 && (() => {
              const deletion = storeDeletion, archive = deletion.operation === "archive";
              const name = agents.find((entry) => entry.id === agent)?.name ?? agent;
              const heading = (archive ? copy.removal.archiveMany : copy.removal.deleteMany)(name, chosen.size);
              return <div className="native-history-removal" role="alertdialog" aria-label={heading}>
                <strong>{heading}</strong>
                <p>{nativeHistoryText(locale, deletion.description)}</p>
                <p>{deletion.reversible ? copy.removal.canUndo : copy.removal.noUndo}</p>
                {chosenRows.some((session) => session.importedSessionId) && <p>{copy.removal.savedStaysMany}</p>}
                {chosenWorking ? <p role="alert">{copy.removal.workingMany}</p> : deletion.requiresClosedHere && chosenRows.some((session) => savedOpen(session) === "open") && <p>{copy.removal.closedFirstMany}</p>}
                {chosenHeld > 0 && <p role="alert">{copy.removal.heldMany(name, chosenHeld)}</p>}
                {deletion.requiresNativeClientsClosed && <label className="native-history-removal-check">
                  <input type="checkbox" checked={closedElsewhereMany} disabled={batch === "running"} onChange={(event) => setClosedElsewhereMany(event.target.checked)} />
                  <span>{copy.removal.clientsClosedMany(name)}</span>
                </label>}
                <div className="native-history-removal-actions">
                  <button className="button danger compact" type="button" disabled={batch === "running" || chosenWorking || (deletion.requiresNativeClientsClosed && !closedElsewhereMany)}
                    onClick={() => void removeChosen()}>{batch === "running" ? (archive ? copy.removal.archiving : copy.removal.deleting) : archive ? copy.removal.confirmArchive : copy.removal.confirmDelete}</button>
                  <button className="button ghost compact" type="button" disabled={batch === "running"} onClick={() => setBatch(undefined)}>{copy.removal.cancel}</button>
                </div>
              </div>;
            })()}
            {batchSaid && <p className="native-history-note native-history-said" role="status"><span>{text.history.chosenDone(batchSaid.done)}</span>
              {batchSaid.notes.map((note) => <span key={note}>{note}</span>)}
              {batchSaid.failed.length > 0 && <span>{text.history.chosenFailed}</span>}{batchSaid.failed.map((line, index) => <span key={`${index}:${line}`}>{line}</span>)}</p>}
            {chosen.size > 0 && <ul className="history-batch-list">{chosenRows.map((session) => <li key={keyOf(session)}>{titleOf(session)}</li>)}</ul>}
          </div> : selected ? <>
            <header><div><h3 title={selected.title}>{titleOf(selected)}</h3><p>{selected.sourceName ?? copy.source(displayAgent?.name ?? selected.identity.agent)}</p><code>{selected.identity.nativeSessionId}</code></div>
              {copies && !saved && <button className="button primary" type="button" disabled={!connected || reading || busy || !read || read.session.busy || !copyWorkspace || Boolean(copyRefused)}
                onClick={() => void continueSession(true)}>{continuing ? copy.opening : copy.continueAsCopy}</button>}
              {/* A copy made before opens again: the service answers with it. */}
              {copies && saved && !readOnly && <button className="button primary" type="button" disabled={!connected || reading || busy || !read || !copyWorkspace}
                onClick={() => void continueSession(true)}>{continuing ? copy.opening : copy.openInSynchord}</button>}
              {readOnly
                ? <button className={copies && !saved ? "button secondary" : "button primary"} type="button" disabled={!connected || reading || busy || !read
                  || !(read.session.importedSessionId || (!read.session.busy && copyWorkspace))} onClick={() => void continueSession()}>{continuing ? (saved ? copy.opening : copy.saving) : saved ? (copies ? copy.openInSynchord : copy.openSaved) : copy.saveReadOnly}</button>
                : selectedOffer?.preview
                ? selectedOffer.resume && <button className="button primary" type="button" disabled={!connected || reading || busy || !(read
                  ? read.session.importedSessionId || (!read.session.busy && read.session.workspacePath && (read.historyComplete || read.truncated || withoutHistory))
                  : unreadable && (selected.importedSessionId || (!selected.busy && selected.workspacePath)))} onClick={() => void continueSession()}>{continuing ? copy.opening : copy.continue}</button>
                : selectedOffer?.resume && <button className="button primary" type="button" disabled={!connected || busy || (!selected.importedSessionId && (selected.busy || !selected.workspacePath))} onClick={() => void continueSession()}>{continuing ? copy.opening : copy.continue}</button>}
              {/* A store that cannot delete shows its button greyed, saying why on
                  hover and on a press: it drew the red one, and a press only
                  swapped a grey note in among the others. */}
              {(selectedDeletion || selectedOffer?.deletionUnavailableReason) && <button className={`icon-button native-history-remove${selectedDeletion ? "" : " unavailable"}`} type="button"
                aria-disabled={!selectedDeletion || undefined} aria-label={selectedDeletion ? removalLabel : copy.removal.cannot(displayName)}
                title={selectedDeletion ? removalLabel : serviceMessage(locale, selectedOffer?.deletionUnavailableReason ?? "")}
                aria-expanded={removal !== undefined} disabled={!connected || busy} onClick={() => { setError(undefined); setRemoval((current) => current ? undefined : "asking"); }}><Icon name="trash" size={16} /></button>}
            </header>
            {removal && selectedDeletion && <NativeHistoryRemoval agentName={displayName} offer={selectedDeletion} saved={Boolean(savedId)} openHere={openHere}
              heldElsewhere={Boolean(read?.session.busy)} removing={removal === "running"} onConfirm={(closed) => void remove(closed)} onCancel={() => setRemoval(undefined)} />}
            {removal && !selectedDeletion && selectedOffer?.deletionUnavailableReason && <div className="native-history-removal unavailable" role="status">
              <strong>{copy.removal.cannot(displayName)}</strong>
              <p>{serviceMessage(locale, selectedOffer.deletionUnavailableReason)}</p>
              <div className="native-history-removal-actions"><button className="button ghost compact" onClick={() => setRemoval(undefined)} type="button">{copy.removal.understood}</button></div>
            </div>}
            {stale && <div className="native-history-removal" role="status">
              <strong>{copy.staleCopy.title}</strong>
              <p>{copy.staleCopy.body(displayName)}</p>
              <div className="native-history-removal-actions">
                <button className="button primary compact" disabled={!connected || continuing} onClick={() => void continueSession(true, true)} type="button">{copy.staleCopy.again}</button>
                <button className="button ghost compact" disabled={!connected || continuing} onClick={() => void openStale()} type="button">{copy.staleCopy.open}</button>
              </div>
            </div>}
            {readOnly && <p className="native-history-note">{copies ? copy.copyOffer : copy.readOnlyOffer}</p>}
            {copies && foreign && !saved && agent === "codex" && <p className="native-history-note">{copy.desktopCopyOffer}</p>}
            {copies && foreign && !copyRefused && <p className="native-history-note native-history-destination">
              {destination?.path ? <span>{copy.copyIn(destination.path)}</span> : destination?.unmapped ? <span title={destination.unmapped || undefined}>{copy.folderUnmapped}</span> : null}
              <button className="text-button" type="button" disabled={!connected || busy} onClick={() => void chooseFolder()}>{copy.chooseFolder}</button>
            </p>}
            {copies && copyRefused && <p className="native-history-note">{nativeHistoryText(locale, copyRefused)}</p>}
            {selectedOffer && !selectedOffer.preview && <p className="native-history-note">{selectedOffer.resume ? copy.noPreview : copy.catalogOnly}</p>}
            {selectedOffer && !selectedOffer.preview && selected.busy && <p>{copy.busy}</p>}
            {reading && <p role="status">{copy.loading}</p>}
            {error && <p className="native-history-error" role="status">{serviceMessage(locale, error)}</p>}
            {read?.session.busy && <p>{copy.busy}</p>}
            {/* Cut to its newest part is not incomplete: the service continues and saves it (`truncated`). */}
            {read && !read.historyComplete && !read.truncated && <p>{readOnly ? copy.partialReadOnly : withoutHistory ? copy.partialContinue : copy.partial}</p>}
            {unreadable && <p className="native-history-note">{copy.unreadable}</p>}
            {read?.truncated && <p className="native-history-note">{copy.truncated}</p>}
            {read?.notes.filter((note) => !(read.truncated && note === EARLIER_OMITTED)).map((note) => <p className="native-history-note" key={note}>{serviceMessage(locale, note)}</p>)}
            {read && <div className="conversation native-history-transcript">
              <ConversationTranscript historical agentName={displayAgent?.name} avatar={<AgentAvatar agent={selected.identity.agent} size={22} presentation={presentations.find((item) => item.agent === selected.identity.agent)} bitmapSrc={avatars[selected.identity.agent]} />}
                turns={turns} workspacePath={read.session.workspacePath ?? ""} onOpenReference={openReference}
                onCopy={(_key, text) => { void navigator.clipboard.writeText(text).catch(() => setError(copy.copyFailed)); }} onCheckHealth={() => undefined} />
              {turns.length === 0 && <p>{copy.noMessages}</p>}
            </div>}
          </> : <>{removed && <p className="native-history-note native-history-said" role="status">{removed.map((line) => <span key={line}>{line}</span>)}</p>}<p>{copy.select}</p></>}
        </section>
  </>;
}
