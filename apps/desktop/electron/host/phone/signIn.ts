import { randomUUID } from "node:crypto";
import { TextDecoder } from "node:util";
import type { AgentHealth } from "../../../src/generated/AgentHealth";
import type { AgentKind } from "../../../src/generated/AgentKind";
import type { CheckAgentsHealthResponse } from "../../../src/generated/CheckAgentsHealthResponse";
import type { ListSessionsResponse } from "../../../src/generated/ListSessionsResponse";
import type { StartAgentAuthParams } from "../../../src/generated/StartAgentAuthParams";
import type { StartAgentAuthResponse } from "../../../src/generated/StartAgentAuthResponse";
import type { TerminalExitNotification } from "../../../src/generated/TerminalExitNotification";
import type { TerminalOutputNotification } from "../../../src/generated/TerminalOutputNotification";
import type { PhoneAccount, PhoneRpcRequest, PhoneSideName, PhoneSignIn } from "../../../src/phoneContract";
import { AgentdRpcError, type AgentdObservation } from "../agentdBridge";
import type { PhoneService } from "./readModel";
import { params, PhoneRpcFailure, sideName } from "./rpc";
import { TerminalText } from "./terminalText";

/**
 * Signing an Agent in again, or into another account, from the phone. The desktop's own sign-in
 * runs (`agent.auth.start`, the Usage page's "Sign in / switch account"): the
 * Agent's login in a terminal on this computer. The phone reads that
 * terminal's screen as words and its links, and types into it the code a
 * sign-in page gives; Antigravity's is asked for its page with a code
 * (`pasteCode`), its other one ending only in this computer's browser.
 */
export const SIGN_IN_READS = new Set(["agent.account", "agent.signIn.read"]);
/** Through the command ledger, as the phone's other operations. */
export const SIGN_IN_OPERATIONS = new Set(["agent.signIn.start", "agent.signIn.type", "agent.signIn.cancel"]);

const AGENT_NAMES: Record<AgentKind, string> = { codex: "Codex", claude: "Claude Code", antigravity: "Antigravity", grok: "Grok Build", muse: "Muse Code" };
const isAgent = (value: unknown): value is AgentKind => typeof value === "string" && Object.hasOwn(AGENT_NAMES, value);
/** What the phone is sent of the screen. */
const TEXT_LIMIT = 16 * 1024;
/** A sign-in nobody finishes is closed. */
const OPEN_LIMIT_MS = 15 * 60_000;
/** An ended one can still be read a while. */
const ENDED_KEEP_MS = 10 * 60_000;
/** Wide enough that no Agent wraps a long link onto two lines. */
const COLUMNS = 1000;
const ROWS = 40;
/** Output that comes before the start's reply names its terminal. */
const EARLY_LIMIT = 256;
const EARLY_KEEP_MS = 10_000;
/** agentd's own refusals, passed on with their codes (main.rs, `agent.auth.start`). */
const REFUSALS = new Set([-32014, -32015, -32016, -32017]);

type Flow = {
  /** The phone that started it reads and types into it alone. */
  flowId: string; agent: AgentKind; deviceId: string; terminalId: string; connectionId: string;
  /** The service it runs on, where the desktop runs two; none, the side in front when it started. */
  side?: PhoneSideName;
  screen: TerminalText; decoder: TextDecoder;
  state: PhoneSignIn["state"]; exitCode?: number; timer: NodeJS.Timeout;
};

/** What the phone shows of an Agent's sign-in: the desktop's Usage card, its account part. */
export function phoneAccount(health: AgentHealth, live: number): PhoneAccount {
  const email = health.account?.email?.trim(), displayName = health.account?.displayName?.trim();
  const detail = health.detail?.trim();
  return {
    agent: health.id, name: AGENT_NAMES[health.id], available: health.available, auth: health.auth,
    ...(email || displayName ? { account: { ...(email ? { email } : {}), ...(displayName ? { displayName } : {}) } } : {}),
    ...(health.subscription?.trim() ? { subscription: health.subscription.trim().slice(0, 200) } : {}),
    ...(detail ? { detail: detail.slice(0, 400) } : {}),
    signIn: health.actions.some((action) => action.id === "sign_in"), live,
    ...(health.authMethod?.trim() ? { authMethod: health.authMethod.trim().slice(0, 80) } : {}),
    // The windows as the desktop's Usage card has them, bounded; which models one covers stays on the desktop.
    quotas: (health.quotas ?? []).slice(0, QUOTA_LIMIT).flatMap((quota) => {
      const label = quota.label?.trim().slice(0, 80);
      if (!label) return [];
      return [{ label, ...share("usedPercent", quota.usedPercent), ...share("remainingPercent", quota.remainingPercent),
        ...(quota.resetsAt?.trim() ? { resetsAt: quota.resetsAt.trim().slice(0, 64) } : {}) }];
    }),
    ...(health.quotasUnavailableReason ? { quotasUnavailableReason: health.quotasUnavailableReason } : {}),
    ...(typeof health.quotasObservedAtMs === "number" && Number.isFinite(health.quotasObservedAtMs) ? { quotasObservedAtMs: health.quotasObservedAtMs } : {}),
  };
}
/** Antigravity reports a window a model, fourteen in 2.19.1; the desktop draws no more than this. */
const QUOTA_LIMIT = 24;
/** A share the Agent measured, alone: none is "not measured", never 0. */
const share = <K extends "usedPercent" | "remainingPercent">(key: K, value: number | undefined) =>
  typeof value === "number" && Number.isFinite(value) && value >= 0 && value <= 100 ? { [key]: value } as Record<K, number> : {};

export class PhoneSignIns {
  private readonly flows = new Map<string, Flow>();
  private early: Array<{ at: number; event: Extract<AgentdObservation, { kind: "notification" }> }> = [];
  /** Starts waiting for their reply: only then is a terminal's output kept before it is known. */
  private starting = 0;
  private readonly unobserve: () => void;

  constructor(private readonly source: PhoneService, private readonly options: {
    /** A conversation a sign-in closed: the desktop reads its list again. */
    closed?(sessionId: string): void; now?: () => number;
  } = {}) {
    this.unobserve = source.observe((event) => this.observed(event));
  }

  dispose(): void {
    this.unobserve();
    this.cancel();
    for (const flow of this.flows.values()) clearTimeout(flow.timer);
    this.flows.clear(); this.early = [];
  }

  /**
   * Ends a revoked phone's sign-ins, or all of them when phone access goes
   * off or Synchord quits: their terminals close, so a link a phone read no
   * longer signs the Agent in.
   */
  cancel(deviceId?: string): void {
    for (const flow of this.flows.values()) {
      if (flow.state !== "running" || (deviceId !== undefined && flow.deviceId !== deviceId)) continue;
      this.end(flow, "cancelled");
      this.closeTerminal(flow);
    }
  }

  /** `agent.account`, `agent.signIn.read`. */
  async read(rpc: PhoneRpcRequest, deviceId: string): Promise<unknown> {
    if (rpc.method === "agent.account") {
      const p = params(rpc.params, ["agent", "side"], ["agent"]);
      if (!isAgent(p.agent)) throw new PhoneRpcFailure(-32602, "Unknown Agent.");
      const agent = p.agent, side = this.side(p.side);
      // That side's account and its running conversations alone (both sides' were counted).
      const [health, sessions] = await Promise.all([
        this.call("agent.health", { agents: [agent] }, side) as Promise<CheckAgentsHealthResponse>,
        this.call("session.list", {}, side) as Promise<ListSessionsResponse>,
      ]);
      const value = health?.agents?.find((entry) => entry.id === agent);
      if (!value) throw new PhoneRpcFailure(-32004, "The desktop did not report this Agent.");
      return { account: phoneAccount(value, live(sessions, agent).length) };
    }
    const flow = this.flowOf(params(rpc.params, ["flowId"]).flowId, deviceId);
    if (!flow) throw new PhoneRpcFailure(-32004, "This sign-in is over. Start it again.");
    return { signIn: view(flow) };
  }

  /** Another phone's sign-in is as good as missing to this one. */
  private flowOf(flowId: unknown, deviceId: string): Flow | undefined {
    const flow = typeof flowId === "string" ? this.flows.get(flowId) : undefined;
    return flow?.deviceId === deviceId ? flow : undefined;
  }

  /** `agent.signIn.start`, `.type`, `.cancel`; each effect after `guard`, marked by `submitted`. */
  async operate(rpc: PhoneRpcRequest, deviceId: string, guard: () => void, submitted: () => void): Promise<unknown> {
    if (rpc.method === "agent.signIn.start") {
      const p = params(rpc.params, ["agent", "closeLive", "side"], ["agent"]);
      if (!isAgent(p.agent) || (p.closeLive !== undefined && typeof p.closeLive !== "boolean")) throw new PhoneRpcFailure(-32602, "Invalid parameters for this phone operation.");
      return { flowId: await this.start(p.agent, deviceId, p.closeLive === true, guard, submitted, this.side(p.side)) };
    }
    const p = params(rpc.params, rpc.method === "agent.signIn.type" ? ["flowId", "text"] : ["flowId"]);
    const flow = this.flowOf(p.flowId, deviceId);
    if (!flow) throw new PhoneRpcFailure(-32004, "This sign-in is over. Start it again.");
    if (rpc.method === "agent.signIn.type") {
      // One line and Enter: the code a page gave, or nothing, the bare Enter
      // Muse Code's sign-in waits for before it polls.
      const text = typeof p.text === "string" ? p.text.trim() : undefined;
      if (text === undefined || text.length > 4096 || /[\p{Cc}\p{Cs}]/u.test(text)) throw new PhoneRpcFailure(-32602, "Paste the code as one line of text.");
      if (flow.state !== "running") throw new PhoneRpcFailure(-32004, "This sign-in is over. Start it again.");
      guard(); submitted();
      await this.call("terminal.write", { terminalId: flow.terminalId, data: `${text}\r` }, flow.side);
      return { accepted: true };
    }
    if (flow.state === "running") {
      guard(); submitted();
      this.end(flow, "cancelled");
      await this.call("terminal.close", { terminalId: flow.terminalId }, flow.side).catch(() => undefined);
    }
    return { cancelled: true };
  }

  private async start(agent: AgentKind, deviceId: string, closeLive: boolean, guard: () => void, submitted: () => void, side?: PhoneSideName): Promise<string> {
    // One at a time for an Agent on a service (told by its connection, named
    // by side or the one in front): the phone that comes back finds its own
    // again; another phone is told one is open, as the service would.
    const connectionId = this.connection(side);
    const open = [...this.flows.values()].find((flow) => flow.agent === agent && flow.connectionId === connectionId && flow.state === "running");
    if (open?.deviceId === deviceId) return open.flowId;
    if (open) throw new PhoneRpcFailure(-32016, "Another phone is signing this Agent in.");
    // The service closes the Agent's running conversations itself, once
    // everything the sign-in needs has passed its checks (`closeLive`, review
    // 3: closed here one by one first, a refusal left them closed for
    // nothing). Those running now are read, for the desktop to read its list
    // again once they may be closed.
    const closing = closeLive ? live(await this.call("session.list", {}, side) as ListSessionsResponse, agent).map((session) => session.sessionId) : [];
    guard(); this.same(connectionId, side); submitted();
    let reply: StartAgentAuthResponse;
    this.starting += 1;
    try {
      reply = await this.call("agent.auth.start", { agent, action: "sign_in", cols: COLUMNS, rows: ROWS, pasteCode: true,
        ...(closeLive ? { closeLive: true } : {}) } satisfies StartAgentAuthParams, side) as StartAgentAuthResponse;
    } catch (error) {
      this.started();
      // Refused, it closed nothing; failing after its checks, it may have.
      if (error instanceof AgentdRpcError && REFUSALS.has(error.code)) throw new PhoneRpcFailure(error.code, error.remoteMessage.slice(0, 400));
      this.reread(closing);
      throw error;
    }
    this.reread(closing);
    if (typeof reply?.terminalId !== "string" || !reply.terminalId) { this.started(); throw new Error("Invalid sign-in acknowledgement"); }
    const flow: Flow = {
      flowId: randomUUID(), agent, deviceId, terminalId: reply.terminalId, connectionId, ...(side ? { side } : {}), screen: new TerminalText(ROWS),
      decoder: new TextDecoder("utf-8"), state: "running",
      timer: setTimeout(() => this.expire(flow), OPEN_LIMIT_MS),
    };
    flow.timer.unref?.();
    this.flows.set(flow.flowId, flow);
    const early = this.early.filter((entry) => terminalOf(entry.event) === flow.terminalId);
    this.early = this.early.filter((entry) => terminalOf(entry.event) !== flow.terminalId);
    for (const entry of early) this.apply(flow, entry.event);
    this.started();
    return flow.flowId;
  }

  /** Conversations the service may have closed: the desktop reads its list again. */
  private reread(sessionIds: string[]): void {
    for (const sessionId of sessionIds) this.options.closed?.(sessionId);
  }

  private started(): void {
    this.starting = Math.max(0, this.starting - 1);
    if (this.starting === 0) this.early = [];
  }

  private observed(event: AgentdObservation): void {
    if (event.kind === "connection") {
      // The service that ran the terminals has gone with them.
      for (const flow of this.flows.values()) if (flow.state === "running" && !this.live(flow.connectionId)) this.end(flow, "failed");
      this.early = [];
      return;
    }
    if (event.kind !== "notification" || (event.method !== "terminal.output" && event.method !== "terminal.exit")) return;
    const terminalId = terminalOf(event);
    if (!terminalId) return;
    const flow = [...this.flows.values()].find((entry) => entry.terminalId === terminalId && entry.connectionId === event.connectionId);
    if (flow) { this.apply(flow, event); return; }
    if (this.starting === 0) return;
    const now = this.now();
    this.early = [...this.early.filter((entry) => now - entry.at < EARLY_KEEP_MS), { at: now, event }].slice(-EARLY_LIMIT);
  }

  private apply(flow: Flow, event: Extract<AgentdObservation, { kind: "notification" }>): void {
    if (event.method === "terminal.output") {
      const data = (event.params as TerminalOutputNotification).data;
      if (flow.state === "running" && Array.isArray(data)) flow.screen.write(flow.decoder.decode(Uint8Array.from(data), { stream: true }));
      return;
    }
    const exit = event.params as TerminalExitNotification;
    if (Number.isSafeInteger(exit.exitCode)) flow.exitCode = exit.exitCode;
    if (flow.state === "running") this.end(flow, exit.exitCode === 0 ? "succeeded" : "failed");
    // Its Agent may sign in again; the service forgets the ended terminal.
    this.closeTerminal(flow);
  }

  private expire(flow: Flow): void {
    if (flow.state !== "running") return;
    this.end(flow, "failed");
    this.closeTerminal(flow);
  }

  /** Without waiting; a service gone has taken its terminals with it. */
  private closeTerminal(flow: Flow): void {
    if (!this.live(flow.connectionId)) return;
    void (flow.side && this.source.callForSide ? this.source.callForSide(flow.side, "terminal.close", { terminalId: flow.terminalId })
      : this.source.call("terminal.close", { terminalId: flow.terminalId })).catch(() => undefined);
  }

  private end(flow: Flow, state: Exclude<PhoneSignIn["state"], "running">): void {
    flow.state = state;
    clearTimeout(flow.timer);
    flow.timer = setTimeout(() => this.flows.delete(flow.flowId), ENDED_KEEP_MS);
    flow.timer.unref?.();
  }

  /** Whether the connection a sign-in runs on is still up (with two services, its own side's). */
  private live(connectionId: string): boolean {
    return this.source.isLive ? this.source.isLive(connectionId) : this.source.connectionId === connectionId;
  }

  /** A side asked for, where this desktop runs two services; none, the side in front. */
  private side(value: unknown): PhoneSideName | undefined {
    if (value === undefined) return undefined;
    if (!sideName(value) || !this.source.callForSide || !this.source.connectionOfSide) throw new PhoneRpcFailure(-32602, "Invalid parameters for this phone operation.");
    return value;
  }

  /** The connection a sign-in starts on: the side's asked for, else the one in front, where the Agent's sign-in goes. */
  private current(side?: PhoneSideName): string | null {
    if (side) return this.source.connectionOfSide?.(side) ?? null;
    return this.source.routeConnection ? this.source.routeConnection("agent.auth.start", {}) : this.source.connectionId;
  }

  private connection(side?: PhoneSideName): string {
    const id = this.current(side);
    if (!id) throw new PhoneRpcFailure(-32041, "Synchord's service is disconnected. Reconnect it on the desktop.");
    return id;
  }

  private same(connectionId: string, side?: PhoneSideName): void {
    if (this.current(side) !== connectionId) throw new PhoneRpcFailure(-32041, "Synchord's service changed. Start the sign-in again.");
  }

  private call(method: "agent.health" | "session.list" | "agent.auth.start" | "terminal.write" | "terminal.close", value: unknown, side?: PhoneSideName): Promise<unknown> {
    this.connection(side);
    return side && this.source.callForSide ? this.source.callForSide(side, method, value) : this.source.call(method, value);
  }

  private now(): number { return (this.options.now ?? Date.now)(); }
}

function live(sessions: ListSessionsResponse, agent: AgentKind) {
  return (sessions?.sessions ?? []).filter((session) => session.agent === agent && session.live);
}

function terminalOf(event: Extract<AgentdObservation, { kind: "notification" }>): string | undefined {
  const value = (event.params as { terminalId?: unknown } | null)?.terminalId;
  return typeof value === "string" ? value : undefined;
}

function view(flow: Flow): PhoneSignIn {
  return { flowId: flow.flowId, agent: flow.agent, text: flow.screen.text(TEXT_LIMIT), links: flow.screen.links(), state: flow.state,
    ...(flow.exitCode !== undefined ? { exitCode: flow.exitCode } : {}) };
}
