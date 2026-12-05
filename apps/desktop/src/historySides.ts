/**
 * The Agents' own histories of both sides in one History (no side is the
 * default): each Agent's stores are the side in front's and the
 * other side's, each of the other side's run by its own service. The Windows
 * user's own store is listed once: WSL's service reads it as its desktop
 * store (the host names it: `codexDesktopStore.ts`, `claudeDesktopStore.ts`,
 * `antigravityDesktopStore.ts`), and Windows' service reads it as its own --
 * for Codex and Claude Code its whole catalog -- so listed from both, every
 * conversation would show twice (a release check saw
 * Claude Code's twice). The copy of the store's own side stays, Windows':
 * only its service knows which of those conversations its Synchord keeps,
 * and WSL's would list them as another program's and delete them. WSL's reading serves while Windows' service is not
 * connected.
 */
import type { AgentEnvironment } from "./desktopHostContract";
import type { AgentKind } from "./generated/AgentKind";
import type { NativeHistoryOffer } from "./generated/NativeHistoryOffer";
import type { NativeHistorySourceOffer } from "./generated/NativeHistorySourceOffer";

/**
 * A store of an Agent's own history. Another side's carries its service and
 * side, its name on that side (`sideName`), and its id there (`storeId`).
 */
export type HistoryStore = NativeHistorySourceOffer & { serviceId?: string; side?: AgentEnvironment; sideName?: string; storeId?: string };

/** The side in front's own catalog, as a store beside another side's: read as the Agent's catalog itself. */
export const FRONT_STORE = "@front";
const OTHER_STORE = "@other";

export interface SideHistory {
  agents: AgentKind[];
  offers: NativeHistoryOffer[];
  /** As the person knows the side: Windows, or WSL with its distribution. */
  name: string;
}

export interface OtherSideHistory extends SideHistory {
  side: AgentEnvironment;
  serviceId: string;
}

/** Where a store's list is read: its side's service and its id there. */
export interface StoreRoute { serviceId?: string; sourceId?: string }

function storeOf(offer: NativeHistoryOffer, id: string, name: string): NativeHistorySourceOffer {
  return { id, name, resume: offer.resume, copyToContinue: offer.copyToContinue ?? false, importReadOnly: offer.importReadOnly ?? false,
    ...(offer.deletion ? { deletion: offer.deletion } : {}), ...(offer.deletionUnavailableReason ? { deletionUnavailableReason: offer.deletionUnavailableReason } : {}) };
}

/**
 * Where a side lists the Windows user's own store of an Agent: its desktop
 * store, or on Windows, Codex's and Claude Code's whole catalog.
 */
function userStore(side: AgentEnvironment, offer: NativeHistoryOffer | undefined): "desktop" | "catalog" | undefined {
  if (!offer) return undefined;
  if (offer.sources?.some((source) => source.id === "desktop")) return "desktop";
  return side === "windows" && !offer.sources?.length && (offer.agent === "codex" || offer.agent === "claude") ? "catalog" : undefined;
}

/** Both sides' Agents and stores; the side in front's alone while the other has none to offer. */
export function bothSidesHistory(front: SideHistory, other: OtherSideHistory | undefined): { agents: AgentKind[]; offers: NativeHistoryOffer[] } {
  if (!other || other.agents.length === 0) return { agents: front.agents, offers: front.offers };
  const frontSide: AgentEnvironment = other.side === "windows" ? "wsl" : "windows";
  const agents = [...front.agents, ...other.agents.filter((agent) => !front.agents.includes(agent))];
  const offers = agents.flatMap((agent): NativeHistoryOffer[] => {
    const mine = front.agents.includes(agent) ? front.offers.find((offer) => offer.agent === agent) : undefined;
    const theirs = other.agents.includes(agent) ? other.offers.find((offer) => offer.agent === agent) : undefined;
    // The Windows user's own store, listed by both: Windows' copy stays.
    const twice = Boolean(userStore(frontSide, mine) && userStore(other.side, theirs));
    const windowsInFront = frontSide === "windows";
    if (!theirs || (twice && windowsInFront && userStore(other.side, theirs) === "catalog")) return mine ? [mine] : [];
    const theirSources = (theirs.sources ?? []).filter((source) => !(twice && windowsInFront && source.id === "desktop"));
    const otherStores: HistoryStore[] = theirs.sources?.length
      ? theirSources.map((source) => ({ ...source, id: `${OTHER_STORE}/${source.id}`, storeId: source.id, sideName: other.name, serviceId: other.serviceId, side: other.side }))
      : [{ ...storeOf(theirs, OTHER_STORE, other.name), serviceId: other.serviceId, side: other.side }];
    if (otherStores.length === 0) return mine ? [mine] : [];
    // With WSL in front, its reading of the Windows store gives way to Windows' own.
    const mineSources = (mine?.sources ?? []).filter((source) => !(twice && !windowsInFront && source.id === "desktop"));
    const frontStores: HistoryStore[] = !mine ? [] : mine.sources?.length ? mineSources : [storeOf(mine, FRONT_STORE, front.name)];
    return [{ ...(mine ?? theirs), agent, sources: [...frontStores, ...otherStores] }];
  });
  return { agents, offers };
}

/** One of the two lists an Agent's history is shown as: everything of one side. */
export interface HistorySideGroup { id: string; side: AgentEnvironment; stores: HistoryStore[] }

/** The side a store's conversations are on: a desktop store is Windows', always. */
export function storeSide(store: HistoryStore, front: AgentEnvironment): AgentEnvironment {
  return store.side ?? (store.id === "desktop" ? "windows" : front);
}

/** An Agent's stores as WSL's and Windows' lists. */
export function sideGroups(stores: readonly HistoryStore[], front: AgentEnvironment): HistorySideGroup[] {
  return (["wsl", "windows"] as const).flatMap((side) => {
    const own = stores.filter((store) => storeSide(store, front) === side);
    return own.length > 0 ? [{ id: `@side/${side}`, side, stores: own }] : [];
  });
}

/** Each of another side's stores, by the id History knows it by. */
export function storeRoutes(offers: readonly NativeHistoryOffer[]): Record<string, StoreRoute> {
  const routes: Record<string, StoreRoute> = {};
  for (const offer of offers) {
    for (const store of (offer.sources ?? []) as HistoryStore[]) {
      if (store.serviceId) routes[store.id] = { serviceId: store.serviceId, ...(store.storeId ? { sourceId: store.storeId } : {}) };
    }
  }
  return routes;
}
