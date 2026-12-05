import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AgentKind } from "./generated/AgentKind";
import type { DurableSession } from "./generated/DurableSession";
import type { ListNativeSessionsResponse } from "./generated/ListNativeSessionsResponse";
import type { NativeSessionIdentity } from "./generated/NativeSessionIdentity";
import type { NativeSessionSummary } from "./generated/NativeSessionSummary";
import { FRONT_STORE, type StoreRoute } from "./historySides";
import { callAgentd } from "./rpc";
import { useUiText } from "./locale";

export function nativeHistoryKey(identity: NativeSessionIdentity): string {
  return JSON.stringify([identity.agent, identity.transport, identity.nativeSessionId]);
}

/**
 * What a page of history is kept under: an Agent's whole catalog, or one of
 * its sources' (Antigravity's CLI and its server keep separate stores). The
 * side in front's catalog beside another side's stores is the catalog itself.
 */
export function catalogKey(agent: AgentKind, sourceId?: string): string {
  return sourceId && sourceId !== FRONT_STORE ? `${agent}/${sourceId}` : agent;
}

export interface NativeHistoryPage {
  sessions: NativeSessionSummary[];
  loading: boolean;
  error?: string;
  nextCursor?: string;
  /** The search these sessions answer, for an Agent the service searches. */
  query?: string;
  /** What the service said of the catalog's latest page: part of a store it could not read. */
  notes?: string[];
  /** It lists what the plain list leaves out too (`includeHidden`). */
  includeHidden?: boolean;
}

/** When a conversation was last active, for ordering: `Unix <seconds>` or a date. */
function activeAt(session: NativeSessionSummary): number {
  const unix = /^Unix\s+(\d+)$/.exec(session.updatedAt ?? "");
  const time = unix ? Number(unix[1]) * 1000 : Date.parse(session.updatedAt ?? "");
  return Number.isFinite(time) ? time : 0;
}

/**
 * Several stores of one side as one list, newest first; one store is its own
 * page. `query` is undefined-distinct while the stores answer different
 * searches, so that a search still under way is asked for again.
 */
export function mergedPage(pages: readonly (NativeHistoryPage | undefined)[]): NativeHistoryPage | undefined {
  if (pages.length <= 1) return pages[0];
  const read = pages.filter((page): page is NativeHistoryPage => Boolean(page));
  if (read.length === 0) return undefined;
  const error = read.find((page) => page.error)?.error;
  const nextCursor = read.find((page) => page.nextCursor)?.nextCursor;
  const notes = read.flatMap((page) => page.notes ?? []);
  return {
    sessions: read.flatMap((page) => page.sessions).sort((left, right) => activeAt(right) - activeAt(left)),
    loading: read.length < pages.length || read.some((page) => page.loading),
    query: read.every((page) => page.query === read[0].query) ? read[0].query : MIXED_SEARCH,
    ...(error ? { error } : {}), ...(nextCursor ? { nextCursor } : {}), ...(notes.length > 0 ? { notes } : {}),
    ...(read.every((page) => page.includeHidden) ? { includeHidden: true } : {}),
  };
}

const MIXED_SEARCH = "\u0000mixed";

/**
 * Reads catalogs on connection; never reads transcripts or opens sessions.
 * `routes`: another side's stores, each read from its own service by its id
 * there (`historySides.ts`).
 */
export function useNativeHistory(connected: boolean, agents: AgentKind[], savedSessions?: readonly DurableSession[], routes: Record<string, StoreRoute> = {}) {
  const copy = useUiText().nativeHistory;
  const routed = useRef(routes);
  routed.current = routes;
  const [pages, setPages] = useState<Record<string, NativeHistoryPage>>({});
  const key = JSON.stringify(agents);
  // Another side's service changing starts the pages again, as a new connection does.
  const sides = JSON.stringify([...new Set(Object.values(routes).map((route) => route.serviceId))].sort());
  const scope = useRef("");
  const epoch = useRef(0);
  const requests = useRef(new Map<string, Promise<ListNativeSessionsResponse>>());
  const serials = useRef(new Map<string, number>());
  /**
   * A page of `agent`'s catalog, or of one of its sources'; `query` asks the
   * service to search it, `includeHidden` to list what its plain list leaves
   * out. Kept under `catalogKey(agent, sourceId)`.
   */
  const load = useCallback(async (kind: AgentKind, cursor?: string, query?: string, sourceId?: string, includeHidden?: boolean) => {
    if (!connected) return;
    const agent = catalogKey(kind, sourceId);
    const currentScope = scope.current;
    const currentEpoch = epoch.current;
    const serial = (serials.current.get(agent) ?? 0) + 1;
    serials.current.set(agent, serial);
    setPages((previous) => ({ ...previous, [agent]: { sessions: previous[agent]?.sessions ?? [], nextCursor: previous[agent]?.nextCursor, query: previous[agent]?.query,
      ...(previous[agent]?.includeHidden ? { includeHidden: true } : {}), loading: true } }));
    const requestKey = JSON.stringify([agent, cursor, query, Boolean(includeHidden)]);
    let request = requests.current.get(requestKey);
    if (!request) {
      const route = sourceId ? routed.current[sourceId] : undefined;
      const storeId = sourceId === FRONT_STORE ? undefined : route ? route.sourceId : sourceId;
      const listParams = { agent: kind, ...(storeId ? { sourceId: storeId } : {}), ...(cursor ? { cursor } : {}), ...(query ? { query } : {}), ...(includeHidden ? { includeHidden: true } : {}) };
      request = route?.serviceId ? callAgentd<ListNativeSessionsResponse>("nativeHistory.list", listParams, route.serviceId) : callAgentd<ListNativeSessionsResponse>("nativeHistory.list", listParams);
      requests.current.set(requestKey, request);
    }
    try {
      const result = await request;
      if (epoch.current !== currentEpoch || scope.current !== currentScope || serials.current.get(agent) !== serial) return;
      if (!Array.isArray(result.sessions)) throw new Error(copy.invalidPage);
      if (cursor && result.nextCursor === cursor) throw new Error(copy.noProgress);
      setPages((previous) => {
        // A later page adds to the one it follows; a page of another search does not.
        const following = cursor && previous[agent]?.query === query && Boolean(previous[agent]?.includeHidden) === Boolean(includeHidden);
        const combined = new Map((following ? previous[agent]?.sessions ?? [] : []).map((session) => [nativeHistoryKey(session.identity), session]));
        for (const session of result.sessions) combined.set(nativeHistoryKey(session.identity), session);
        return { ...previous, [agent]: { sessions: [...combined.values()], nextCursor: result.nextCursor, query, loading: false,
          ...(includeHidden ? { includeHidden: true } : {}), ...(result.notes?.length ? { notes: result.notes } : {}) } };
      });
    } catch (error) {
      if (epoch.current === currentEpoch && scope.current === currentScope && serials.current.get(agent) === serial) {
        setPages((previous) => ({ ...previous, [agent]: { sessions: previous[agent]?.sessions ?? [], nextCursor: previous[agent]?.nextCursor, query: previous[agent]?.query,
          ...(previous[agent]?.includeHidden ? { includeHidden: true } : {}), loading: false, error: error instanceof Error ? error.message : copy.failed } }));
      }
    } finally {
      if (requests.current.get(requestKey) === request) requests.current.delete(requestKey);
    }
  }, [connected, copy]);
  useEffect(() => {
    const nextScope = connected ? `${key}|${sides}` : "";
    if (scope.current !== nextScope) {
      scope.current = nextScope;
      epoch.current++;
      requests.current.clear();
      serials.current.clear();
      setPages({});
    }
    if (connected) for (const agent of JSON.parse(key) as AgentKind[]) void load(agent);
    // Serial checks also make StrictMode's effect replay share the query.
    return () => { for (const [agent, serial] of serials.current) serials.current.set(agent, serial + 1); };
  }, [connected, key, sides, load]);
  const currentPages = useMemo(() => {
    if (!savedSessions) return pages;
    const savedIds = new Set(savedSessions.map((session) => session.sessionId));
    const origins = new Map(savedSessions.flatMap((session) => session.nativeOrigin ? [[nativeHistoryKey(session.nativeOrigin), session.sessionId] as const] : []));
    return Object.fromEntries(Object.entries(pages).map(([agent, page]) => [agent, { ...page, sessions: page.sessions.map((session) => ({
      ...session,
      importedSessionId: origins.get(nativeHistoryKey(session.identity)) ?? (session.importedSessionId && savedIds.has(session.importedSessionId) ? session.importedSessionId : undefined),
    })) }])) as Record<string, NativeHistoryPage>;
  }, [pages, savedSessions]);
  return { pages: currentPages, load };
}
