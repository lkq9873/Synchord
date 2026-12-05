import { randomUUID } from "node:crypto";
import { AgentdRpcError, type AgentdBridge, type AgentdObservation } from "../agentdBridge";
import type { ApprovalRequest } from "../../../src/generated/ApprovalRequest";
import type { UserInputRequest } from "../../../src/generated/UserInputRequest";
import type { AgentDescriptor } from "../../../src/generated/AgentDescriptor";
import type { CollaborationRun } from "../../../src/generated/CollaborationRun";
import type { ListRunsResponse } from "../../../src/generated/ListRunsResponse";
import type { RunResponse } from "../../../src/generated/RunResponse";
import type { ListAgentsResponse } from "../../../src/generated/ListAgentsResponse";
import type { ListSessionsResponse } from "../../../src/generated/ListSessionsResponse";
import type { InspectSessionResponse } from "../../../src/generated/InspectSessionResponse";
import type { AgentKind } from "../../../src/generated/AgentKind";
import type { CheckAgentsHealthResponse } from "../../../src/generated/CheckAgentsHealthResponse";
import type { ReadSessionQuotaResponse } from "../../../src/generated/ReadSessionQuotaResponse";
import type { SessionQuota } from "../../../src/generated/SessionQuota";
import type { SessionOverview } from "../../../src/generated/SessionOverview";
import type { SessionEventNotification } from "../../../src/generated/SessionEventNotification";
import type { PhoneAgent, PhoneCatalog, PhoneDismissReason, PhonePending, PhoneRunSummary, PhoneRunView, PhoneSessionSummary,
  PhoneSessionView, PhoneServiceState, PhoneSideName, PhoneState, PhoneWorkflowState } from "../../../src/phoneContract";
import { phoneAgent } from "./conversations";
import { PhoneError } from "./policy";
import { PhoneRpcFailure } from "./rpc";
import { phoneRun, phoneRunSummaries, runSummary } from "./runs";

export type PhoneService = Pick<AgentdBridge, "connectionId" | "call" | "observe"> & Partial<Pick<AgentdBridge, "respondDecision" | "getPendingRequests" | "setRetainDecisions" | "enableDecisionBroker">> & {
  /** With two services (`ServiceHub`): whether a connection kept is still up, on either side. */
  isLive?(connectionId: string): boolean;
  /** With two services: the connection a call would go to now. */
  routeConnection?(method: string, params: unknown): string | null;
  /** With two services: a call to the side a folder runs on (`ServiceHub.callForPath`). */
  callForPath?(path: string, method: string, params: unknown): Promise<unknown>;
  /** With two services: a call to one side by name (`ServiceHub.callForSide`), for the accounts page. */
  callForSide?(side: PhoneSideName, method: string, params: unknown): Promise<unknown>;
  /** With two services: that side's connection now, none while it is down. */
  connectionOfSide?(side: PhoneSideName): string | null;
};
export type PhoneNotification = { method: string; params: unknown };
const STATE_EVENTS = new Set(["turn_started", "turn_completed", "agent_exited", "tasks_changed", "config_options_changed"]);
/** An Agent's account reading stands for a conversation not running this long, unless asked again: each starts the Agent's CLI. */
const ACCOUNT_QUOTA_KEEP_MS = 5 * 60_000;
const unavailableWorkflows = (): PhoneWorkflowState => ({ revision: 0, observing: false, runs: [],
  unavailableReason: "The desktop workflow bridge is not implemented yet." });

/** Projection only. Reverse requests still belong to the existing desktop. */
export class PhoneReadModel {
  private catalog: ListSessionsResponse | null = null;
  private catalogGeneration: string | null = null;
  private readonly pending = new Map<string, PhonePending>();
  /** By Agent and folder: each side its own account. */
  private readonly accountQuotas = new Map<string, { at: number; value: SessionQuota }>();
  private readonly listeners = new Set<(event: PhoneNotification) => void>();
  /**
   * Each service's live connection, by its side (one service has none): two
   * services can both send request id 1, and one reconnecting withdraws only
   * what it asked.
   */
  private readonly generations = new Map<string, string | null>();
  private revision = 0;
  private lastState = "";
  private timer: ReturnType<typeof setInterval> | undefined;
  private refreshTimer: ReturnType<typeof setTimeout> | undefined;
  private refreshInFlight: Promise<void> | undefined;
  private refreshAgain = false;
  private readonly unobserve: (() => void) | undefined;
  private running = false;
  private operations = false;
  // Collaboration runs, read whole on the desktop's side (`run.list`, `run.changed`) and kept as summaries.
  private readonly runs = new Map<string, PhoneRunSummary>();
  private runsGeneration: string | null = null;
  private runsLoading = false;
  private runsUnavailable: string | undefined;
  // A failed reading is tried again after a while, not at every refresh.
  private runsRetryAt = 0;

  constructor(private readonly service: () => PhoneServiceState, private readonly source?: PhoneService, private readonly workflows: () => PhoneWorkflowState = unavailableWorkflows) {
    this.unobserve = source?.observe((event) => this.observed(event));
  }
  start(): void {
    if (this.running) return;
    this.running = true;
    this.timer = setInterval(() => void this.refresh().catch(() => undefined), 2000);
    this.timer.unref();
    this.requestRefresh();
  }
  stop(): void {
    this.running = false;
    clearInterval(this.timer); clearTimeout(this.refreshTimer);
    this.timer = this.refreshTimer = undefined;
  }
  dispose(): void { this.stop(); this.unobserve?.(); this.listeners.clear(); }
  subscribe(listener: (event: PhoneNotification) => void): () => void {
    this.listeners.add(listener); return () => this.listeners.delete(listener);
  }
  state(): PhoneState {
    const service = this.service();
    const observing = service.connected && this.catalogGeneration === service.connectionId;
    const catalog: PhoneCatalog | null = this.catalog ? {
      projects: this.catalog.projects,
      sessions: this.catalog.sessions.map((session) => this.summary(session, observing)),
    } : null;
    return {
      revision: this.revision, service, catalog, pending: service.connected ? [...this.pending.values()] : [],
      tasks: this.catalog ? this.catalog.sessions.map(({ sessionId, tasks }) => ({ sessionId,
        tasks: observing || !tasks ? tasks : { ...tasks, observing: false, liveBackground: [] },
      })) : null, workflows: this.workflows(),
      runs: { observing: service.connected && this.runsGeneration === service.connectionId && !this.runsUnavailable, runs: phoneRunSummaries(this.runs.values()),
        ...(this.runsUnavailable ? { unavailableReason: this.runsUnavailable } : {}) },
    };
  }
  private summary(value: SessionOverview, connected = true): PhoneSessionSummary {
    const { sessionId, workspaceRoot, workspacePath, agent, agentVersion, transport, title,
      favorite, archived, createdAtUnixMs, updatedAtUnixMs, activeTurnId } = value;
    const pending = { approvals: 0, inputs: 0 };
    for (const entry of this.pending.values()) {
      if (entry.request.sessionId === sessionId) pending[entry.kind === "approval" ? "approvals" : "inputs"]++;
    }
    // A project is its folder, or any folder under its root (a team's worktrees).
    const projectName = this.catalog?.projects.find((project) => project.workspacePath === workspacePath)?.name?.trim()
      || this.catalog?.projects.find((project) => project.workspaceRoot === workspaceRoot)?.name?.trim();
    const enabled = this.operations && connected;
    const action = (available: boolean) => ({ available: enabled && available,
      ...(!enabled ? { reason: "Phone operations are unavailable." } : !available ? { reason: "This action is unavailable in the current conversation state." } : {}) });
    return { sessionId, workspaceRoot, workspacePath, agent, agentVersion, transport, title, favorite, archived,
      createdAtUnixMs, updatedAtUnixMs, runtime: connected ? value.runtime : null, live: connected ? value.live : null,
      ...(connected && activeTurnId ? { activeTurnId } : {}), ...(projectName ? { projectName } : {}), pending, actions: { start: action(value.runtime === "ready" && !activeTurnId && !value.unavailableReason),
        cancel: action(value.live && !!activeTurnId), steer: action(value.live && !!activeTurnId && value.acceptsTurnSteering) } };
  }
  setOperations(enabled: boolean): void { this.operations = enabled; this.changed(); }
  workflowsChanged(): void { this.changed(); }
  refreshAfterOperation(): void { this.requestRefresh(); }
  connection(): string {
    if (!this.source?.connectionId || !this.service().connected) throw this.disconnected();
    return this.source.connectionId;
  }
  operationInspect(sessionId: string): Promise<InspectSessionResponse> {
    return this.connectedCall("session.inspect", { sessionId }) as Promise<InspectSessionResponse>;
  }
  async operationCall(method: "session.open" | "session.create" | "session.setConfigOption" | "session.update" | "session.delete" | "turn.start" | "turn.cancel" | "turn.steer" | "task.stop" | "task.message"
    | "run.stop" | "run.judge" | "run.resume" | "run.retryReview" | "run.adopt" | "run.discard" | "run.speak", params: unknown, generation: string): Promise<unknown> {
    if (this.connection() !== generation) throw new PhoneRpcFailure(-32041, "Synchord's service changed.");
    const value = await this.source!.call(method, params);
    if (this.source?.connectionId !== generation) throw new Error("Operation connection changed after submission");
    return value;
  }
  answer(kind: "approval" | "input", requestId: string, response: unknown, generation: string): void {
    if (!this.source?.respondDecision) throw new PhoneRpcFailure(-32601, "Phone decisions are unavailable.");
    this.source.respondDecision(kind, requestId, response, generation);
  }
  async call(method: "session.events" | "session.readToolImage" | "session.readToolOutput" | "task.read" | "session.subagents.list" | "session.subagents.read" | "session.launchOptions", params: unknown): Promise<unknown> {
    return this.connectedCall(method, params);
  }
  /**
   * A conversation's allowance: its own reading while it runs; otherwise its
   * Agent's account reading, as the desktop's context control falls back to
   * Usage's (App.tsx, `allowance`), agentd keeping a reading for running
   * conversations only (-32001). The person found the phone's sheet failing on
   * a conversation a sign-in had closed.
   */
  async quota(sessionId: string, refresh: boolean): Promise<ReadSessionQuotaResponse> {
    try { return await this.connectedCall("session.quota", { sessionId, refresh }) as ReadSessionQuotaResponse; }
    catch (error) {
      if (!(error instanceof AgentdRpcError) || error.code !== -32001) throw error;
      const session = await this.sessionOf(sessionId);
      if (!session) throw error;
      const agent = session.agent;
      // The account of the side the conversation runs on: WSL's and Windows' may differ.
      const key = `${agent}\n${session.workspacePath}`;
      const kept = this.accountQuotas.get(key);
      if (!refresh && kept && Date.now() - kept.at < ACCOUNT_QUOTA_KEEP_MS) return { quota: { ...kept.value } };
      const health = ((await this.connectedCall("agent.health", { agents: [agent] }, session.workspacePath)) as CheckAgentsHealthResponse)?.agents?.find((entry) => entry.id === agent);
      if (!health) throw error;
      const value: SessionQuota = { revision: 0, status: health.quotas.length > 0 ? "ready" : "unavailable", windows: health.quotas,
        readAtMs: health.quotasObservedAtMs ?? Date.now(), ...(health.quotasUnavailableReason ? { unavailableReason: health.quotasUnavailableReason } : {}) };
      this.accountQuotas.set(key, { at: Date.now(), value });
      return { quota: { ...value } };
    }
  }
  private async sessionOf(sessionId: string): Promise<{ agent: AgentKind; workspacePath: string } | undefined> {
    const known = this.catalog?.sessions.find((session) => session.sessionId === sessionId)
      ?? ((await this.connectedCall("session.list", {})) as ListSessionsResponse).sessions.find((session) => session.sessionId === sessionId);
    return known ? { agent: known.agent, workspacePath: known.workspacePath } : undefined;
  }
  /**
   * `route`: a folder, to the side it runs on, or a side by name, where the
   * desktop runs two services; none, the side in front.
   */
  private async connectedCall(method: string, params: unknown, route?: string | { side: PhoneSideName }): Promise<unknown> {
    const id = this.source?.connectionId;
    if (!id || !this.service().connected) throw this.disconnected();
    let result: unknown;
    try {
      result = typeof route === "string" && route && this.source!.callForPath ? await this.source!.callForPath(route, method, params)
        : typeof route === "object" ? await this.sideCall(route.side, method, params)
          : await this.source!.call(method, params);
    }
    catch (error) {
      if (this.source?.connectionId !== id || !this.service().connected) throw this.disconnected();
      throw error;
    }
    if (this.source?.connectionId !== id || !this.service().connected) throw this.disconnected();
    return result;
  }
  /** One run, read now, for a phone: its diffs left out and long words cut (`runs.ts`). */
  async run(runId: string): Promise<PhoneRunView> {
    const value = await this.connectedCall("run.get", { runId }) as RunResponse;
    if (!value?.run || value.run.runId !== runId) throw new PhoneRpcFailure(-32004, "Collaboration run not found.");
    if (this.keepRun(value.run)) this.changed();
    return phoneRun(value.run);
  }
  /** A run as an operation's answer carried it. */
  runChanged(run: CollaborationRun): void { if (this.keepRun(run)) this.changed(); }
  private keepRun(run: CollaborationRun): boolean {
    if (!run || typeof run.runId !== "string" || !Number.isSafeInteger(run.version)) return false;
    const known = this.runs.get(run.runId);
    if (known && known.version >= run.version) return false;
    this.runs.set(run.runId, runSummary(run));
    return true;
  }
  /** Every run, once a connection: a service without runs says so, and nothing is retried against it. */
  private loadRuns(generation: string): void {
    if (this.runsLoading) return;
    this.runsLoading = true;
    void this.connectedCall("run.list", { workspacePath: null }).then((value) => {
      if (generation !== this.source?.connectionId) return;
      for (const run of (value as ListRunsResponse).runs ?? []) this.keepRun(run);
      this.runsGeneration = generation; this.runsUnavailable = undefined;
      this.changed();
    }, (error) => {
      if (generation !== this.source?.connectionId) return;
      if (!(error instanceof AgentdRpcError) || error.code !== -32601) { this.runsRetryAt = Date.now() + 30_000; return; }
      this.runsGeneration = generation; this.runsUnavailable = "The installed service has no collaboration runs.";
      this.changed();
    }).finally(() => { this.runsLoading = false; });
  }
  async list(): Promise<PhoneCatalog> { await this.refresh(); if (!this.catalog) throw this.disconnected(); return this.state().catalog!; }
  async inspect(sessionId: string): Promise<PhoneSessionView> {
    const value = await this.connectedCall("session.inspect", { sessionId }) as InspectSessionResponse;
    return { session: this.summary(value.session), snapshot: value.snapshot, live: value.session.live,
      ...(value.session.unavailableReason ? { unavailableReason: value.session.unavailableReason } : {}) };
  }
  async head(sessionId: string): Promise<number> { return (await this.inspect(sessionId)).snapshot.seq; }
  /**
   * The Agents as the desktop last discovered them: the saved discovery,
   * never a new probe. `workspacePath`: those of the side that folder runs
   * on, for a new conversation there (no side is the default).
   */
  async agents(route?: string | { side: PhoneSideName }): Promise<AgentDescriptor[]> {
    return ((await this.connectedCall("agent.list", { cached: true }, route)) as ListAgentsResponse).agents;
  }
  async phoneAgents(route?: string | { side: PhoneSideName }): Promise<PhoneAgent[]> { return (await this.agents(route)).map(phoneAgent); }
  /** A side by name, refused as a parameter where this desktop does not run it. */
  private async sideCall(side: PhoneSideName, method: string, params: unknown): Promise<unknown> {
    if (!this.source?.callForSide || !this.service().sides?.some((entry) => entry.side === side)) {
      throw new PhoneRpcFailure(-32602, "This desktop does not run a Synchord service there.");
    }
    return await this.source.callForSide(side, method, params);
  }
  async tasks(sessionId?: string): Promise<unknown> {
    await this.list();
    const state = this.state();
    if (sessionId && !state.catalog!.sessions.some((session) => session.sessionId === sessionId)) {
      throw new PhoneRpcFailure(-32004, "Conversation not found.");
    }
    return { sessions: state.tasks!.filter((group) => !sessionId || group.sessionId === sessionId), workflows: state.workflows };
  }
  private refresh(): Promise<void> {
    if (!this.source?.connectionId || !this.service().connected) return Promise.reject(this.disconnected());
    if (this.refreshInFlight) return this.refreshInFlight;
    const generation = this.source.connectionId;
    const promise = this.connectedCall("session.list", {}).then((value) => {
      if (generation !== this.source?.connectionId) return;
      this.catalog = value as ListSessionsResponse;
      this.catalogGeneration = generation;
      this.changed();
      if (this.runsGeneration !== generation && Date.now() >= this.runsRetryAt) this.loadRuns(generation);
    }).finally(() => {
      if (this.refreshInFlight === promise) this.refreshInFlight = undefined;
      if (this.refreshAgain) { this.refreshAgain = false; this.requestRefresh(); }
    });
    this.refreshInFlight = promise;
    return promise;
  }
  private requestRefresh(): void {
    if (!this.running || this.refreshTimer) return;
    if (this.refreshInFlight) { this.refreshAgain = true; return; }
    this.refreshTimer = setTimeout(() => {
      this.refreshTimer = undefined; void this.refresh().catch(() => undefined);
    }, 50);
    this.refreshTimer.unref();
  }
  private observed(event: AgentdObservation & { side?: string }): void {
    if (event.kind === "connection") {
      const side = event.side ?? "";
      const before = this.generations.get(side) ?? null;
      if (event.connectionId === before) return;
      this.generations.set(side, event.connectionId);
      const previous: PhonePending[] = [];
      if (before !== null) {
        for (const [key, entry] of this.pending) {
          if (!key.startsWith(`${before}:`)) continue;
          this.pending.delete(key);
          previous.push(entry);
        }
      }
      this.refreshInFlight = undefined;
      this.runsRetryAt = 0;
      this.emit({ method: "phone.connection", params: {} }); // Internal: clear watches before state.
      for (const entry of previous) this.dismissNotification(entry, "service_disconnected");
      this.changed(); this.requestRefresh(); return;
    }
    if (![...this.generations.values()].includes(event.connectionId)) return;
    const key = event.kind === "notification" ? "" : `${event.connectionId}:${String(event.id)}`;
    if (event.kind === "request") {
      const request = event.params as ApprovalRequest | UserInputRequest;
      if (!request || typeof request.sessionId !== "string") return;
      let entry: PhonePending;
      if (event.method === "approval.request" && "approvalId" in request && Array.isArray((request as ApprovalRequest).options)) {
        entry = { kind: "approval", requestId: event.requestId ?? randomUUID(), request: request as ApprovalRequest };
      } else if (event.method === "input.request" && "inputId" in request && Array.isArray((request as UserInputRequest).fields)) {
        entry = { kind: "input", requestId: event.requestId ?? randomUUID(), request: request as UserInputRequest };
      } else return;
      this.pending.set(key, entry);
      this.emit({ method: event.method, params: { requestId: entry.requestId, request: entry.request } });
      this.changed(); return;
    }
    if (event.kind === "settled") { this.dismiss(key, event.reason); return; }
    if (event.method === "session.event") {
      const notification = event.params as SessionEventNotification;
      const update = notification?.event;
      if (!update || !Number.isSafeInteger(update.seq) || update.seq < 1 || typeof update.sessionId !== "string") return;
      this.emit({ method: "session.event", params: notification });
      if (update.event.type === "turn_completed" || update.event.type === "agent_exited") {
        this.withdraw((entry) => entry.request.sessionId === update.sessionId
          && (update.event.type === "agent_exited" || entry.request.turnId === update.turnId));
      }
      // Catalog refreshes coalesce; every transcript event above is delivered.
      if (STATE_EVENTS.has(update.event.type)) this.requestRefresh();
    } else if (event.method === "approval.dismiss") {
      const id = (event.params as { approvalId?: string })?.approvalId;
      this.withdraw((entry) => entry.kind === "approval" && entry.request.approvalId === id);
    } else if (event.method === "input.dismiss") {
      const id = (event.params as { inputId?: string })?.inputId;
      this.withdraw((entry) => entry.kind === "input" && entry.request.inputId === id);
    } else if (event.method === "run.changed") {
      // The whole record arrives here, on the desktop's side; a phone is given its summary with the state.
      const run = (event.params as { run?: CollaborationRun })?.run;
      if (run && this.keepRun(run)) this.changed();
    } else if (event.method === "run.deleted") {
      // Deleted with its own conversations: the phone's list loses both.
      const id = (event.params as { runId?: string })?.runId;
      if (id && this.runs.delete(id)) this.changed();
      this.requestRefresh();
    } else if (event.method === "session.released") {
      const id = (event.params as { sessionId?: string })?.sessionId;
      this.withdraw((entry) => entry.request.sessionId === id); this.requestRefresh();
    }
  }
  private withdraw(predicate: (entry: PhonePending) => boolean): void {
    for (const [key, entry] of this.pending) if (predicate(entry)) this.dismiss(key, "withdrawn");
  }
  private dismiss(key: string, reason: PhoneDismissReason): void {
    const entry = this.pending.get(key); if (!entry) return;
    this.pending.delete(key);
    this.dismissNotification(entry, reason);
    this.changed();
  }
  private dismissNotification(entry: PhonePending, reason: PhoneDismissReason): void {
    this.emit({ method: `${entry.kind}.dismiss`, params: { requestId: entry.requestId, reason,
      ...(entry.kind === "approval" ? { approvalId: entry.request.approvalId } : { inputId: entry.request.inputId }) } });
  }
  private changed(): void {
    const state = this.state(); const text = JSON.stringify({ ...state, revision: 0 });
    if (text === this.lastState) return;
    this.lastState = text; this.revision++; this.emit({ method: "phone.state", params: { ...state, revision: this.revision } });
  }
  private emit(event: PhoneNotification): void { for (const listener of this.listeners) listener(event); }
  private disconnected(): PhoneError { return new PhoneError(503, "service_unavailable", "Synchord's service is disconnected. Reconnect it on the desktop."); }
}
