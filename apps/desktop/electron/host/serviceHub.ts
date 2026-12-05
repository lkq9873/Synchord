/**
 * Both services at once: the Windows
 * service and the WSL one, each its own process, state and Agents, run side
 * by side, and every project belongs to one of them.
 *
 * The rules this hub keeps are the contract's, not a merge of two lists:
 *
 * - **A message goes back where it came from.** A conversation, a terminal, a
 *   project is its service's: a call about one goes to the connection that
 *   reported it, an approval's answer to the connection that asked, never to
 *   the one in front. Two services can both send RPC id 1; nothing here keys
 *   by the number alone.
 * - **What a service reported is remembered as its.** Its conversations,
 *   projects, terminals and the rest are learned from what it answered and
 *   announced -- a service names only its own -- and a folder is told by how
 *   it is written: `C:\...` or `\\server\...` is Windows', `/...` the
 *   Linux side's. Nothing is guessed from a resemblance between the two.
 * - **Lists are read from each and kept apart.** A project carries its
 *   service (`environment`); the conversations listed under it are that
 *   service's. One side failing to answer leaves the other's list whole.
 * - **One side ending is that side's.** Its pending approvals are settled by
 *   its own connection; the other runs on. A reconnection must reach the same
 *   durable service (`expectedServiceId`), and two connections that name the
 *   same one are refused.
 *
 * The "primary" side is the one the person chose for where Agents run: what
 * has no owner of its own -- the Agents' list, settings, usage -- is asked
 * there, as before there were two.
 */
import { AgentdBridge, ConnectFailureError, type AgentdObservation } from "./agentdBridge";
import { DecisionError } from "./phone/broker";
import type { PhoneDesktopRequest } from "../../src/phoneContract";
import type { RpcId } from "./jsonRpc";
import type { ServiceEnvironment } from "../../src/generated/ServiceEnvironment";

export type ServiceSide = "wsl" | "windows" | "local";

export interface HubServiceStatus {
  side: ServiceSide;
  primary: boolean;
  state: "disconnected" | "connecting" | "connected" | "failed";
  serviceId?: string;
  environment?: ServiceEnvironment;
  /** The last attempt's failure, encoded as the bridge encodes one. */
  failure?: string;
  /** What its service said of the Agents' own histories on connecting (`agentd.initialize`): History lists both sides'. */
  nativeHistoryAgents?: string[];
  nativeHistory?: unknown[];
}

/** Observations as the hub passes them on: whose they are, too. */
export type HubObservation = AgentdObservation & { side?: ServiceSide };

/** Where a call goes when the caller knows: a durable service, or a side. */
export interface CallTarget {
  serviceId?: string;
  side?: ServiceSide;
}

/** Lists read from every side and kept apart: reviews and scheduled tasks too, since no side is the default. */
const FAN_OUT = new Set(["state.snapshot", "session.list", "run.list", "review.list", "schedule.list"]);
/**
 * What every service is told alike: the person's settings too (titles and
 * their models, the preferred Agent and model, the Agents hidden and their
 * order), which each service keeps and applies to its own conversations;
 * written to the side in front alone, the other side's went on with its own.
 */
const BROADCAST = new Set(["desktop.capabilities", "settings.update"]);
/** Answers too large or too foreign to learn identities from. */
const UNLEARNED = new Set(["session.events", "session.readToolOutput", "session.readToolImage", "session.readSearchWindow",
  "workspace.readFile", "workspace.readImage", "workspace.previewFile", "git.readDiff", "git.pr.diff", "git.history", "usage.today",
  "agent.list", "agent.health", "nativeHistory.list"]);

/** Keys whose values name a conversation. */
const SESSION_KEYS = ["sessionId", "session_id", "originSessionId", "headSessionId", "parentSessionId", "reviewerSessionId", "leadSessionId", "memberSessionId"] as const;
/** Keys whose values are another identity a service owns. */
const OWNED_KEYS = ["terminalId", "workspaceRoot", "projectId", "runId", "reviewId", "sectionId", "scheduleId", "teamId", "taskId", "operationId"] as const;
/** Keys whose values are folders, in the Agents' namespace. */
const PATH_KEYS = ["workspacePath", "workspace_path", "repository", "repositoryPath", "path", "targetPath", "directory", "cwd", "folder", "root"] as const;
/** How many objects of one answer are looked through: a long list's every conversation, still a few milliseconds. */
const LEARN_BUDGET = 50_000;

/** Which side a folder belongs to, by how it is written; none for a relative one. */
export function sideOfPath(path: unknown): "windows" | "posix" | undefined {
  if (typeof path !== "string" || !path) return undefined;
  if (/^[A-Za-z]:[\\/]/.test(path) || /^\\\\/.test(path)) return "windows";
  if (path.startsWith("/")) return "posix";
  return undefined;
}

interface Side {
  side: ServiceSide;
  bridge: AgentdBridge;
  state: HubServiceStatus["state"];
  failure?: string;
  /** The durable service this side reached, kept while Synchord runs. */
  expected?: { key: string; serviceId: string };
  /** The live connection, while one is up. */
  connectionId: string | null;
  /** The Agents' own histories as its service offered them on connecting. */
  history?: { agents: string[]; offers: unknown[] };
}

export class ServiceHub {
  private readonly sides = new Map<ServiceSide, Side>();
  private primarySide: ServiceSide;
  /** What each service reported, by identity: conversation, terminal, project and the rest. */
  private readonly owners = new Map<string, ServiceSide>();
  private readonly observers = new Set<(event: HubObservation) => void>();
  private readonly statusListeners = new Set<() => void>();

  constructor(bridges: Partial<Record<ServiceSide, AgentdBridge>>, primary: ServiceSide) {
    for (const [side, bridge] of Object.entries(bridges) as [ServiceSide, AgentdBridge | undefined][]) {
      if (!bridge) continue;
      const entry: Side = { side, bridge, state: "disconnected", connectionId: null };
      this.sides.set(side, entry);
      // Every request then carries its connection and its own key, so an
      // answer reaches the service that asked even when both used id 1.
      bridge.enableDecisionBroker();
      bridge.observe((event) => this.observed(entry, event));
    }
    if (!this.sides.has(primary)) throw new Error(`no service for ${primary}`);
    this.primarySide = primary;
  }

  get primary(): ServiceSide {
    return this.primarySide;
  }

  /** The side asked for what has no owner of its own; both keep running. */
  setPrimary(side: ServiceSide): void {
    if (!this.sides.has(side)) throw new Error(`no service for ${side}`);
    if (this.primarySide === side) return;
    this.primarySide = side;
    this.statusChanged();
  }

  bridge(side: ServiceSide): AgentdBridge | undefined {
    return this.sides.get(side)?.bridge;
  }

  /** Every side this desktop can run, primary first. */
  sideNames(): ServiceSide[] {
    return [this.primarySide, ...[...this.sides.keys()].filter((side) => side !== this.primarySide)];
  }

  status(): HubServiceStatus[] {
    return this.sideNames().map((name) => {
      const side = this.sides.get(name)!;
      const service = side.bridge.service;
      return {
        side: name,
        primary: name === this.primarySide,
        state: side.state,
        ...(service ? { serviceId: service.scope.serviceId, environment: service.environment } : {}),
        ...(side.failure && side.state === "failed" ? { failure: side.failure } : {}),
        ...(side.history && side.state === "connected" ? { nativeHistoryAgents: side.history.agents, nativeHistory: side.history.offers } : {}),
      };
    });
  }

  onStatus(listener: () => void): () => void {
    this.statusListeners.add(listener);
    return () => this.statusListeners.delete(listener);
  }

  private statusChanged(): void {
    for (const listener of this.statusListeners) {
      try { listener(); } catch { /* A listener cannot break a connection. */ }
    }
  }

  /**
   * Connect one side. `key` names what it runs (its distribution, say): a
   * reconnection of the same key must reach the durable service it reached
   * before, and a service another side already holds is refused.
   */
  async connect(name: ServiceSide, key: string, open: (bridge: AgentdBridge, expectedServiceId: string | undefined) => Promise<unknown>): Promise<unknown> {
    const side = this.sides.get(name);
    if (!side) throw new Error(`no service for ${name}`);
    const expected = side.expected?.key === key ? side.expected.serviceId : undefined;
    const wasConnected = side.bridge.connectionId !== null;
    if (!wasConnected) {
      side.state = "connecting";
      side.failure = undefined;
      this.statusChanged();
    }
    let initialized: unknown;
    try {
      initialized = await open(side.bridge, expected);
      const serviceId = side.bridge.service?.scope.serviceId;
      if (serviceId) {
        const holder = [...this.sides.values()].find((other) => other !== side && other.bridge.connectionId !== null && other.bridge.service?.scope.serviceId === serviceId);
        if (holder) {
          // A copied state folder: two processes claiming one service.
          await side.bridge.disconnect();
          throw new ConnectFailureError("serviceChanged", `the ${holder.side} service already holds ${serviceId}`);
        }
        side.expected = { key, serviceId };
      }
    } catch (error) {
      if (side.bridge.connectionId === null) {
        side.state = "failed";
        side.failure = error instanceof Error ? error.message : String(error);
        this.statusChanged();
      }
      throw error;
    }
    side.state = "connected";
    side.failure = undefined;
    side.connectionId = side.bridge.connectionId;
    const capabilities = (initialized as { capabilities?: { nativeHistoryAgents?: unknown; nativeHistory?: unknown } } | null)?.capabilities;
    side.history = Array.isArray(capabilities?.nativeHistoryAgents) && Array.isArray(capabilities?.nativeHistory)
      ? { agents: (capabilities.nativeHistoryAgents as unknown[]).filter((agent): agent is string => typeof agent === "string"), offers: capabilities.nativeHistory as unknown[] }
      : undefined;
    this.statusChanged();
    return initialized;
  }

  async disconnect(name?: ServiceSide): Promise<void> {
    const names = name ? [name] : [...this.sides.keys()];
    await Promise.all(names.map(async (each) => {
      const side = this.sides.get(each);
      if (!side) return;
      await side.bridge.disconnect();
      side.state = "disconnected";
      side.failure = undefined;
      this.statusChanged();
    }));
  }

  connected(name: ServiceSide): boolean {
    return (this.sides.get(name)?.bridge.connectionId ?? null) !== null;
  }

  /**
   * Every live connection, as one generation: an action read under it is
   * refused once any side has changed, so nothing is replayed onto a new
   * instance (contract 6). Null while none is up.
   */
  get connectionId(): string | null {
    const live = [...this.sides.values()].map((side) => side.bridge.connectionId).filter((id): id is string => id !== null).sort();
    return live.length > 0 ? live.join("+") : null;
  }

  /** Whether a connection a caller kept is still up, on whichever side. */
  isLive(connectionId: string): boolean {
    return [...this.sides.values()].some((side) => side.bridge.connectionId === connectionId);
  }

  /** The connection a call would go to now, as `call` would choose it. */
  routeConnection(method: string, params: unknown, target?: CallTarget): string | null {
    return this.route(method, params, target).bridge.connectionId;
  }

  /**
   * A call to the side a folder runs on, by how it is written: what a caller
   * lists for a new conversation there, the phone's Agents (no side is the
   * default). One service alone, or a folder of no side, goes as
   * any call does; a side that is down says so.
   */
  async callForPath(path: string, method: string, params: unknown): Promise<unknown> {
    if (this.sides.size < 2) return await this.call(method, params);
    const written = sideOfPath(path);
    const side = written === "windows" ? "windows" : written === "posix" ? (this.sides.has("wsl") ? "wsl" : "local") : undefined;
    return await this.call(method, params, side && this.sides.has(side) ? { side } : undefined);
  }

  /**
   * A call to one side by name: the phone's accounts page shows one side at a
   * time, as Usage and accounts does. A side this desktop does not run is
   * refused, never sent to the other.
   */
  async callForSide(side: ServiceSide, method: string, params: unknown): Promise<unknown> {
    if (!this.sides.has(side)) throw new Error("This desktop runs no Synchord service there.");
    return await this.call(method, params, { side });
  }

  /** That side's connection now: none while it is down, or where this desktop does not run it. */
  connectionOfSide(side: ServiceSide): string | null {
    return this.sides.get(side)?.bridge.connectionId ?? null;
  }

  async call(method: string, params: unknown, target?: CallTarget): Promise<unknown> {
    if (!target && FAN_OUT.has(method)) return await this.fanOut(method, params);
    if (!target && BROADCAST.has(method)) return await this.broadcast(method, params);
    const side = this.route(method, params, target);
    // What belongs to a side that is down is not sent to the other: it says so.
    if (side.side !== this.primarySide && side.bridge.connectionId === null) throw new Error("The Synchord service this belongs to is not connected.");
    const result = await side.bridge.call(method, params);
    if (!UNLEARNED.has(method)) this.learn(result, side.side);
    return result;
  }

  private route(method: string, params: unknown, target?: CallTarget): Side {
    if (target?.serviceId) {
      const side = [...this.sides.values()].find((each) => each.bridge.service?.scope.serviceId === target.serviceId);
      if (!side) throw new Error("The Synchord service this belongs to is not connected.");
      return side;
    }
    if (target?.side) {
      const side = this.sides.get(target.side);
      if (!side) throw new Error("The Synchord service this belongs to is not connected.");
      return side;
    }
    return this.sides.get(this.ownerOf(method, params) ?? this.primarySide)!;
  }

  /** Whose a call's subject is: an identity a service reported, else a folder by its writing. */
  private ownerOf(method: string, params: unknown): ServiceSide | undefined {
    if (this.sides.size < 2 || !params || typeof params !== "object") return undefined;
    // A managed worktree is named by its id alone once listed.
    const worktree = (params as { id?: unknown }).id;
    if (method.startsWith("git.worktree.") && typeof worktree === "string") {
      const owner = this.owners.get(`worktree:${worktree}`);
      if (owner) return owner;
    }
    const records = [params as Record<string, unknown>];
    for (const nested of ["owner", "target", "source", "session"]) {
      const value = (params as Record<string, unknown>)[nested];
      if (value && typeof value === "object" && !Array.isArray(value)) records.push(value as Record<string, unknown>);
    }
    // A scheduled task's destination names its conversation or folder (`schedule.create`, `schedule.update`).
    const definition = (params as Record<string, unknown>).definition;
    const destination = definition && typeof definition === "object" ? (definition as Record<string, unknown>).destination : undefined;
    if (destination && typeof destination === "object" && !Array.isArray(destination)) records.push(destination as Record<string, unknown>);
    for (const record of records) {
      for (const key of SESSION_KEYS) {
        const owner = typeof record[key] === "string" ? this.owners.get(`s:${record[key] as string}`) : undefined;
        if (owner) return owner;
      }
      const ids = record.sessionIds;
      if (Array.isArray(ids)) {
        for (const id of ids) {
          const owner = typeof id === "string" ? this.owners.get(`s:${id}`) : undefined;
          if (owner) return owner;
        }
      }
      for (const key of OWNED_KEYS) {
        const owner = typeof record[key] === "string" ? this.owners.get(`${key}:${record[key] as string}`) : undefined;
        if (owner) return owner;
      }
    }
    for (const record of records) {
      for (const key of PATH_KEYS) {
        const written = sideOfPath(record[key]);
        if (written === "windows" && this.sides.has("windows")) return "windows";
        if (written === "posix") {
          if (this.sides.has("wsl")) return "wsl";
          if (this.sides.has("local")) return "local";
        }
      }
    }
    return undefined;
  }

  /** Remember every identity a service named as its own. */
  private learn(value: unknown, side: ServiceSide): void {
    if (this.sides.size < 2) return;
    let budget = LEARN_BUDGET;
    const visit = (node: unknown, depth: number) => {
      if (budget-- <= 0 || depth > 5 || !node || typeof node !== "object") return;
      if (Array.isArray(node)) {
        for (const item of node) visit(item, depth + 1);
        return;
      }
      const record = node as Record<string, unknown>;
      for (const key of SESSION_KEYS) {
        if (typeof record[key] === "string" && record[key]) this.owners.set(`s:${record[key] as string}`, side);
      }
      for (const key of OWNED_KEYS) {
        if (typeof record[key] === "string" && record[key]) this.owners.set(`${key}:${record[key] as string}`, side);
      }
      if (typeof record.id === "string" && record.id && typeof record.repositoryPath === "string") this.owners.set(`worktree:${record.id}`, side);
      // A scheduled task is named by its own id once listed; its controls name it `taskId`.
      if (typeof record.id === "string" && record.id && record.definition && typeof record.definition === "object" && typeof record.revision === "number") this.owners.set(`taskId:${record.id}`, side);
      for (const [key, child] of Object.entries(record)) {
        if (child && typeof child === "object" && key !== "events" && key !== "turns" && key !== "content" && key !== "output") visit(child, depth + 1);
      }
    };
    visit(value, 0);
  }

  /** Each side's list, the primary's first; a side that fails to answer is left out, the primary's failure is the call's. */
  private async fanOut(method: string, params: unknown): Promise<unknown> {
    const live = this.sideNames().map((name) => this.sides.get(name)!).filter((side) => side.side === this.primarySide || side.bridge.connectionId !== null);
    const answers = await Promise.allSettled(live.map((side) => side.bridge.call(method, params)));
    const primary = answers[0];
    if (primary.status === "rejected") throw primary.reason;
    const parts: { side: ServiceSide; value: Record<string, unknown> }[] = [];
    answers.forEach((answer, index) => {
      if (answer.status === "fulfilled" && answer.value && typeof answer.value === "object") {
        this.learn(answer.value, live[index].side);
        parts.push({ side: live[index].side, value: answer.value as Record<string, unknown> });
      }
    });
    if (parts.length === 1) return parts[0].value;
    const merged: Record<string, unknown> = { ...parts[0].value };
    for (const key of ["projects", "sessions", "sections", "runs", "reviews", "tasks", "activeRuns"]) {
      const lists = parts.map((part) => part.value[key]).filter(Array.isArray) as unknown[][];
      if (lists.length > 0) merged[key] = lists.flat();
    }
    return merged;
  }

  private async broadcast(method: string, params: unknown): Promise<unknown> {
    const live = this.sideNames().map((name) => this.sides.get(name)!).filter((side) => side.side === this.primarySide || side.bridge.connectionId !== null);
    const answers = await Promise.allSettled(live.map((side) => side.bridge.call(method, params)));
    if (answers[0].status === "rejected") throw answers[0].reason;
    return answers[0].value;
  }

  /** An answer from the workbench, to the connection that asked (its key says which). */
  respond(id: RpcId, result: unknown, requestId?: string, connectionId?: string): void {
    const holders = [...this.sides.values()].filter((side) => side.bridge.connectionId !== null
      && (connectionId ? side.bridge.connectionId === connectionId : true));
    if (holders.length === 1 || connectionId) {
      const side = holders[0];
      if (!side) throw new Error("the agentd request is no longer pending");
      side.bridge.respond(id, result, requestId, connectionId);
      return;
    }
    // Without its connection an answer is only taken where one service alone
    // waits on that id: two waiting would make it a guess.
    const waiting = holders.filter((side) => side.bridge.getPendingRequests().requests.some((request) => String(request.id) === String(id)));
    if (waiting.length !== 1) throw new Error("the agentd request is no longer pending");
    waiting[0].bridge.respond(id, result, requestId, connectionId);
  }

  respondDecision(kind: "approval" | "input", requestId: string, result: unknown, generation: string): void {
    if (generation !== this.connectionId) throw new DecisionError(-32040, "This request is no longer pending.");
    const side = [...this.sides.values()].find((each) => each.bridge.getPendingRequests().requests.some((request) => request.requestId === requestId));
    if (!side || side.bridge.connectionId === null) throw new DecisionError(-32040, "This request is no longer pending.");
    side.bridge.respondDecision(kind, requestId, result, side.bridge.connectionId);
  }

  getPendingRequests(): { connectionId: string | null; requests: PhoneDesktopRequest[] } {
    return { connectionId: this.connectionId, requests: [...this.sides.values()].flatMap((side) => side.bridge.getPendingRequests().requests) };
  }

  enableDecisionBroker(): void {
    for (const side of this.sides.values()) side.bridge.enableDecisionBroker();
  }

  setRetainDecisions(enabled: boolean): void {
    for (const side of this.sides.values()) side.bridge.setRetainDecisions(enabled);
  }

  rendererLost(message: string): number {
    return [...this.sides.values()].reduce((count, side) => count + side.bridge.rendererLost(message), 0);
  }

  settlePendingReverse(message: string): number {
    return [...this.sides.values()].reduce((count, side) => count + side.bridge.settlePendingReverse(message), 0);
  }

  pendingReverseCount(): number {
    return [...this.sides.values()].reduce((count, side) => count + side.bridge.pendingReverseCount(), 0);
  }

  /** Every side's observations, each marked with its side. */
  observe(observer: (event: HubObservation) => void): () => void {
    this.observers.add(observer);
    for (const side of this.sides.values()) {
      try {
        observer({ kind: "connection", connectionId: side.bridge.connectionId, side: side.side });
        if (side.bridge.connectionId) {
          for (const request of side.bridge.getPendingRequests().requests) {
            observer({ kind: "request", connectionId: side.bridge.connectionId, id: request.id, method: request.method, params: request.params,
              ...(request.requestId ? { requestId: request.requestId } : {}), side: side.side });
          }
        }
      } catch { /* An observer is isolated from the services. */ }
    }
    return () => this.observers.delete(observer);
  }

  private observed(side: Side, event: AgentdObservation): void {
    if (event.kind === "connection") {
      const changed = side.connectionId !== event.connectionId;
      side.connectionId = event.connectionId;
      if (event.connectionId === null && side.state === "connected") side.state = "disconnected";
      if (changed) this.statusChanged();
    } else if (event.kind === "notification") {
      this.learnNotification(event.method, event.params, side.side);
    } else if (event.kind === "request") {
      this.learnNotification(event.method, event.params, side.side);
    }
    for (const observer of this.observers) {
      try { observer({ ...event, side: side.side }); } catch { /* An observer cannot break delivery. */ }
    }
  }

  /** What a notification names is its service's. */
  learnNotification(method: string, params: unknown, side: ServiceSide): void {
    if (this.sides.size < 2) return;
    if (method === "session.event") {
      const sessionId = (params as { event?: { sessionId?: unknown } } | null)?.event?.sessionId;
      if (typeof sessionId === "string" && sessionId) this.owners.set(`s:${sessionId}`, side);
      return;
    }
    if (method === "terminal.output") {
      const terminalId = (params as { terminalId?: unknown } | null)?.terminalId;
      if (typeof terminalId === "string" && terminalId) this.owners.set(`terminalId:${terminalId}`, side);
      return;
    }
    this.learn(params, side);
  }

  /** The side whose service reported this conversation, if any did. */
  sessionSide(sessionId: string): ServiceSide | undefined {
    return this.owners.get(`s:${sessionId}`);
  }

  /** The side a connection belongs to. */
  sideOfConnection(connectionId: string): ServiceSide | undefined {
    return [...this.sides.values()].find((side) => side.bridge.connectionId === connectionId)?.side;
  }
}

/** The side a connect failure's message belongs to, for words that say which. */
export function hubSideName(side: ServiceSide): string {
  return side === "windows" ? "Windows" : side === "wsl" ? "WSL" : "local";
}

export { ConnectFailureError };
export type { PhoneDesktopRequest };
