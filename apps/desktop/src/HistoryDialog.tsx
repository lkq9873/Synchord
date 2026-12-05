import { useEffect, useState } from "react";
import { AgentAvatar } from "./AgentIdentity";
import type { AgentPresentationPreference } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { DurableSession } from "./generated/DurableSession";
import type { NativeHistoryOffer } from "./generated/NativeHistoryOffer";
import type { NativeHistorySourceOffer } from "./generated/NativeHistorySourceOffer";
import type { AgentEnvironment } from "./desktopHostContract";
import { sideGroups, type HistoryStore } from "./historySides";
import { Icon, type IconName } from "./Icon";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { NativeHistoryPane } from "./NativeHistoryPane";
import { SavedHistoryPane } from "./SavedHistoryPane";
import { catalogKey, type NativeHistoryPage } from "./useNativeHistory";

/**
 * What the History window lists: Synchord's own conversations, or one
 * Agent's own history -- one of its stores, where it keeps several (Antigravity's CLI and its server apart).
 */
export type HistorySource = { kind: "saved"; show: "all" | "archived" } | { kind: "agent"; agent: AgentKind; sourceId?: string };

const sourceKey = (source: HistorySource) => source.kind === "saved" ? `saved:${source.show}` : `agent:${catalogKey(source.agent, source.sourceId)}`;

/**
 * One window for history: its sources on the left -- Synchord's conversations, all of
 * them or the archived, then each Agent's own (its CLI's, its service's) --
 * the chosen source's list in the middle, and the chosen conversation on the
 * right with what can be done to it there.
 */
export function HistoryDialog({ sessions = [], allAgents, agents, pages, connected, offers = [], frontSide = "wsl", initialSource, onLoad, onClose, onContinue, openState, onCloseOpen,
  onOpenSaved = () => undefined, onArchiveSaved = () => undefined, onDeleteSaved = async () => false, presentations = [], avatars = {} }: {
  /** Every conversation saved in Synchord. */
  sessions?: readonly DurableSession[];
  /** Every Agent, for a saved conversation's name; the Agents with a history of their own when omitted. */
  allAgents?: readonly AgentDescriptor[];
  /** The Agents whose own history the service reads. */
  agents: AgentDescriptor[];
  /** By `catalogKey`: an Agent's, or one of its sources'. */
  pages: Partial<Record<string, NativeHistoryPage>>;
  connected: boolean;
  offers?: readonly NativeHistoryOffer[];
  /** The side whose service is in front: its stores are that side's. */
  frontSide?: AgentEnvironment;
  /** Synchord's conversations unless said otherwise. */
  initialSource?: HistorySource;
  onLoad: (agent: AgentKind, cursor?: string, query?: string, sourceId?: string, includeHidden?: boolean) => Promise<void>;
  onClose: () => void;
  /** `copied`: continued as a copy of the service's own; the original was left as it was. */
  onContinue: (session: DurableSession, copied: boolean) => Promise<void>;
  /** Whether a conversation saved here is open now, and working. */
  openState?: (sessionId: string) => "open" | "working" | undefined;
  /** Closes a conversation open here, before its Agent's own copy is deleted. */
  onCloseOpen?: (sessionId: string) => Promise<void>;
  onOpenSaved?: (session: DurableSession) => Promise<unknown> | void;
  onArchiveSaved?: (session: DurableSession, archived: boolean) => Promise<unknown> | void;
  onDeleteSaved?: (sessionId: string) => Promise<boolean>;
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
}) {
  const uiText = useUiText();
  const copy = uiText.history;
  // This computer, as the start page and the New project card name it; WSL short in this narrow list.
  const thisComputer = uiText.workspaceHome.newProject.thisComputer;
  const [chosen, setSource] = useState<HistorySource>(initialSource ?? { kind: "saved", show: "all" });
  // The chosen Agent folded by a second press on it.
  const [folded, setFolded] = useState<AgentKind>();
  // A pane in the middle of opening, continuing or deleting is not left.
  const [busy, setBusy] = useState(false);
  const dialogRef = useModalBehavior(true, () => { if (!busy) onClose(); });
  const archived = sessions.filter((session) => session.archived);
  const storesOf = (agent: AgentKind): HistoryStore[] => offers.find((offer) => offer.agent === agent)?.sources ?? [];
  const groupsOf = (agent: AgentKind) => sideGroups(storesOf(agent), frontSide);
  // Each store's first page is read once the window is open, so that it can
  // say how many it holds.
  const wanted = agents.flatMap((agent) => storesOf(agent.id).map((store) => catalogKey(agent.id, store.id))).filter((key) => !pages[key]).join("|");
  useEffect(() => {
    if (!connected || !wanted) return;
    for (const agent of agents) for (const store of storesOf(agent.id)) if (!pages[catalogKey(agent.id, store.id)]) void onLoad(agent.id, undefined, undefined, store.id);
    // `wanted` names exactly what is missing; the rest are read as they are.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connected, wanted]);
  const empty = (agent: AgentKind, store: NativeHistorySourceOffer) => {
    const page = pages[catalogKey(agent, store.id)];
    return Boolean(page && !page.loading && !page.error && !page.query && page.sessions.length === 0 && !page.nextCursor);
  };
  // An Agent with stores is shown by one side: the one asked for, or its first with anything in it.
  const groupFor = (agent: AgentKind, sourceId?: string) => {
    const groups = groupsOf(agent);
    return groups.find((group) => group.id === sourceId || group.stores.some((store) => store.id === sourceId))
      ?? groups.find((group) => group.stores.some((store) => !empty(agent, store))) ?? groups[0];
  };
  const shownGroup = chosen.kind === "agent" && storesOf(chosen.agent).length > 0 ? groupFor(chosen.agent, chosen.sourceId) : undefined;
  const source: HistorySource = chosen.kind === "agent" && shownGroup ? { ...chosen, sourceId: shownGroup.id } : chosen;
  const current = sourceKey(source);
  const count = (page: NativeHistoryPage | undefined) => page ? `${page.sessions.length}${page.nextCursor ? "+" : ""}` : undefined;
  const sideCount = (agent: AgentKind, stores: readonly HistoryStore[]) => {
    const read = stores.map((store) => pages[catalogKey(agent, store.id)]).filter((page): page is NativeHistoryPage => Boolean(page));
    return read.length > 0 ? `${read.reduce((sum, page) => sum + page.sessions.length, 0)}${read.some((page) => page.nextCursor) ? "+" : ""}` : undefined;
  };
  const entry = (to: HistorySource, label: string, count: string | undefined, mark: { icon: IconName } | { agent: AgentKind }) =>
    <button type="button" key={sourceKey(to)} aria-pressed={sourceKey(to) === current} disabled={busy} onClick={() => setSource(to)}>
      {"icon" in mark ? <Icon name={mark.icon} size={15} /> : <AgentAvatar agent={mark.agent} size={16} presentation={presentations.find((item) => item.agent === mark.agent)} bitmapSrc={avatars[mark.agent]} />}
      <span className="history-source-name">{label}</span>{count !== undefined && <>{" "}<small>{count}</small></>}
    </button>;
  return <div className="dialog-backdrop" onClick={(event) => { if (event.target === event.currentTarget && !busy) onClose(); }}>
    <div className="native-history-dialog history-dialog" role="dialog" aria-modal="true" aria-label={copy.title} ref={dialogRef} tabIndex={-1}>
      <header><div><h2>{copy.title}</h2><p>{copy.description}</p></div><button aria-label={copy.close} className="dialog-close" disabled={busy} onClick={onClose} title={copy.close} type="button"><Icon name="close" size={14} /></button></header>
      <div className="native-history-body history-body">
        <nav className="history-sources" aria-label={copy.sources}>
          <span className="history-group">{copy.savedGroup}</span>
          {entry({ kind: "saved", show: "all" }, copy.all, String(sessions.length), { icon: "message" })}
          {entry({ kind: "saved", show: "archived" }, copy.archived, String(archived.length), { icon: "archive" })}
          {agents.length > 0 && <span className="history-group">{copy.ownGroup}</span>}
          {agents.map((agent) => {
            const stores = storesOf(agent.id);
            // What has been read so far; more may follow.
            if (stores.length === 0) return entry({ kind: "agent", agent: agent.id }, agent.name, count(pages[agent.id]), { agent: agent.id });
            // Folded to one row like any other Agent until it is chosen (its stores always open under it stood out);
            // choosing it opens on its first store with anything in it.
            // Chosen, it opens; pressed again it folds, and opens again on the
            // next press (it only folded when another
            // Agent was chosen).
            const chosenHere = source.kind === "agent" && source.agent === agent.id;
            const open = chosenHere && folded !== agent.id;
            const total = sideCount(agent.id, stores);
            return <div className="history-agent-stores" key={agent.id} role="group" aria-label={agent.name}>
              <button type="button" className="history-agent-row" aria-expanded={open} disabled={busy}
                onClick={() => { if (!chosenHere) { setFolded(undefined); setSource({ kind: "agent", agent: agent.id }); } else setFolded((current) => current === agent.id ? undefined : agent.id); }}>
                <AgentAvatar agent={agent.id} size={16} presentation={presentations.find((item) => item.agent === agent.id)} bitmapSrc={avatars[agent.id]} />
                <span className="history-source-name">{agent.name}</span>{total !== undefined && <>{" "}<small>{total}</small></>}
              </button>
              {/* Its two lists, WSL's and Windows', an empty one too with its 0. */}
              {open && groupsOf(agent.id).map((group) => entry({ kind: "agent", agent: agent.id, sourceId: group.id }, group.side === "windows" ? thisComputer : "WSL", sideCount(agent.id, group.stores), { icon: "history" }))}
            </div>;
          })}
        </nav>
        {source.kind === "saved"
          ? <SavedHistoryPane key={current} sessions={source.show === "archived" ? archived : sessions} agents={allAgents ?? agents} connected={connected} liveState={openState}
              onOpen={onOpenSaved} onArchive={onArchiveSaved} onDelete={onDeleteSaved} onClose={onClose} onBusy={setBusy} presentations={presentations} avatars={avatars} />
          : <NativeHistoryPane key={current} agent={source.agent} stores={shownGroup?.stores} side={shownGroup?.side} agents={agents} pages={pages} connected={connected} offers={offers} onLoad={onLoad} onClose={onClose}
              onContinue={onContinue} openState={openState} onCloseOpen={onCloseOpen} onBusy={setBusy} presentations={presentations} avatars={avatars} />}
      </div>
    </div>
  </div>;
}
