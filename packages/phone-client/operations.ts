import { PHONE_COMMAND_RETENTION_MS, type PhoneBootstrap, type PhoneFeature, type PhoneState } from "../../apps/desktop/src/phoneContract";
import type { ApprovalResponse } from "../../apps/desktop/src/generated/ApprovalResponse";
import type { UserInputResponse } from "../../apps/desktop/src/generated/UserInputResponse";
import type { StartTurnResponse } from "../../apps/desktop/src/generated/StartTurnResponse";
import type { CancelTurnResponse } from "../../apps/desktop/src/generated/CancelTurnResponse";
import type { SteerTurnResponse } from "../../apps/desktop/src/generated/SteerTurnResponse";
import type { SessionTaskControlResponse } from "../../apps/desktop/src/generated/SessionTaskControlResponse";
import type { PhoneImageAttachment } from "../../apps/desktop/src/phoneContract";
import { phoneImages } from "./images";
import { readPhoneCommand } from "./commandRecovery";
export { readPhoneCommand } from "./commandRecovery";
import { Gateway, GatewayError, PhoneRpcError, RPC_ERRORS, newRequestId } from "./gateway";

/** Bootstrap and live state must both belong to the current socket connection. */
export interface PhoneActionObservation {
  foreground: boolean;
  socketOpen: boolean;
  socketGeneration: number;
  bootstrapGeneration?: number;
  stateGeneration?: number;
  bootstrap?: Pick<PhoneBootstrap, "bootId" | "features">;
  state?: PhoneState;
}

export class PhoneActionUnavailable extends Error {
  constructor(message: string) { super(message); this.name = "PhoneActionUnavailable"; }
}

type Method = "turn.start" | "turn.steer" | "turn.cancel" | "approval.respond" | "input.respond" | "task.stop" | "task.message" | "workflow.stop" | "session.create" | "session.configure" | "session.update" | "session.delete"
  | "run.stop" | "run.judge" | "run.resume" | "run.retryReview" | "run.adopt" | "run.discard" | "run.speak";
/** What the desktop answers a run's press with: the run's new version, read whole with `readRun`. */
export type PhoneRunAck = { runId: string; version: number; status: string };
export type PhoneCommandStatus = "ready" | "sending" | "retryable" | "completed" | "refused" | "unknown";
type ReadyObservation = { bootId: string; connectionId: string; state: PhoneState; features: readonly PhoneFeature[] };
export interface PhoneCommandCheckpoint {
  version: 1;
  method: Method;
  id: string;
  encodedParams: string;
  owner: { bootId: string; connectionId: string };
  firstSentAt?: number;
  unknown: boolean;
}
function unavailable(message: string): never { throw new PhoneActionUnavailable(message); }
const unknownOutcome = () => new PhoneRpcError(RPC_ERRORS.outcomeUnknown, "The command outcome is unknown. Refresh history and state; do not submit it under a new id.");

/** One immutable user intent, including its id and exact owner. No automatic retry. */
export class PhoneCommand<T> {
  private statusValue: PhoneCommandStatus = "ready";
  private attempt?: Promise<T>;
  private firstSentAt?: number;
  private readonly encodedParams: string;

  constructor(
    readonly method: Method,
    params: Record<string, unknown>,
    readonly id: string,
    private readonly gateway: Pick<Gateway, "rpc">,
    private readonly check: (retry: boolean) => void,
    private readonly now: () => number,
    private readonly identity?: { bootId: string; connectionId: string },
    recovery?: { firstSentAt: number; unknown: boolean },
  ) {
    // Drafts/answers remain editable in the UI without changing a retry's content.
    this.encodedParams = JSON.stringify(params);
    if (recovery) {
      this.firstSentAt = recovery.firstSentAt;
      this.statusValue = recovery.unknown || now() < recovery.firstSentAt || now() - recovery.firstSentAt >= PHONE_COMMAND_RETENTION_MS ? "unknown" : "retryable";
    }
  }

  get status(): PhoneCommandStatus { return this.statusValue; }
  checkpoint(): PhoneCommandCheckpoint {
    if (!this.identity) throw new Error("This command has no recoverable desktop identity.");
    return { version: 1, method: this.method, id: this.id, encodedParams: this.encodedParams, owner: { ...this.identity },
      firstSentAt: this.firstSentAt, unknown: this.statusValue === "unknown" };
  }

  run(beforeDispatch?: (record: PhoneCommandCheckpoint) => Promise<void>): Promise<T> {
    if (this.attempt && !["ready", "retryable"].includes(this.statusValue)) return this.attempt;
    if (this.statusValue === "unknown") return Promise.reject(unknownOutcome());
    const previous = this.statusValue;
    this.statusValue = "sending";
    const attempt = Promise.resolve().then(async () => {
      // Check immediately before dispatch, including a background transition
      // between a button press and this microtask. A local refusal sent nothing.
      const retry = this.firstSentAt !== undefined;
      try { this.check(retry); }
      catch (cause) {
        this.statusValue = cause instanceof PhoneRpcError && cause.code === RPC_ERRORS.outcomeUnknown ? "unknown" : previous;
        throw cause;
      }
      const now = this.now();
      if (this.firstSentAt !== undefined && (now < this.firstSentAt || now - this.firstSentAt >= PHONE_COMMAND_RETENTION_MS)) {
        this.statusValue = "unknown"; throw unknownOutcome();
      }
      this.firstSentAt ??= now;
      try {
        if (beforeDispatch) {
          await beforeDispatch(this.checkpoint());
          // Saving can outlive the foreground, connection or ledger window.
          this.check(retry);
          const afterSave = this.now();
          if (afterSave < this.firstSentAt || afterSave - this.firstSentAt >= PHONE_COMMAND_RETENTION_MS) throw unknownOutcome();
        }
        const result = await this.gateway.rpc<unknown>(this.method, JSON.parse(this.encodedParams) as Record<string, unknown>, this.id);
        const acknowledged = this.acknowledgement(result);
        this.statusValue = "completed";
        return acknowledged;
      } catch (cause) {
        this.statusValue = cause instanceof PhoneRpcError ? cause.code === RPC_ERRORS.outcomeUnknown ? "unknown" : "refused"
          : cause instanceof GatewayError && cause.status < 500 && ![408, 429].includes(cause.status) ? "refused" : "retryable";
        throw cause;
      }
    });
    this.attempt = attempt;
    return attempt;
  }

  private acknowledgement(result: unknown): T {
    if (!result || typeof result !== "object" || Array.isArray(result)) throw unknownOutcome();
    const reply = result as Record<string, unknown>;
    if (this.method === "session.configure") {
      const expected = JSON.parse(this.encodedParams) as Record<string, unknown>;
      if (reply.configId !== expected.configId || reply.value !== expected.value) throw unknownOutcome();
      return { configId: reply.configId, value: reply.value } as T;
    }
    const field = this.method === "session.create" ? "sessionId" : this.method === "turn.start" ? "turnId" : this.method === "turn.cancel" ? "cancelled"
      : this.method === "approval.respond" || this.method === "input.respond" ? "answered" : this.method === "session.delete" ? "deleted" : "accepted";
    const value = reply[field];
    if (field === "turnId" || field === "sessionId" ? typeof value !== "string" || !value
      : field === "answered" || this.method === "workflow.stop" || this.method === "session.update" ? value !== true : typeof value !== "boolean") throw unknownOutcome();
    return { [field]: value } as T;
  }
}

/** Shared admission and retry identity for every native phone operation. */
export class PhoneCommandFactory {
  constructor(
    private readonly gateway: Pick<Gateway, "rpc">,
    private readonly observe: () => PhoneActionObservation,
    private readonly requestId: () => string = newRequestId,
    private readonly now: () => number = Date.now,
  ) {}

  ready(): ReadyObservation {
    const value = this.observe();
    if (!value.foreground) unavailable("Return to the app before submitting an action.");
    if (!value.socketOpen || value.stateGeneration !== value.socketGeneration || value.bootstrapGeneration !== value.socketGeneration
      || !value.bootstrap || !value.state) unavailable("Wait for the desktop's fresh connection and state.");
    if (!value.bootstrap.features.includes("operations")) unavailable("This desktop does not offer phone operations.");
    if (!value.state.service.connected || !value.state.service.connectionId) unavailable("The desktop's Agent service is disconnected.");
    return { bootId: value.bootstrap.bootId, connectionId: value.state.service.connectionId, state: value.state, features: value.bootstrap.features };
  }

  prepare<T>(method: Method, params: Record<string, unknown>, owner: ReadyObservation, available: (state: PhoneState, features: readonly PhoneFeature[]) => void): PhoneCommand<T> {
    available(owner.state, owner.features);
    return new PhoneCommand<T>(method, params, this.requestId(), this.gateway, (retry) => {
      const current = this.ready();
      if (current.bootId !== owner.bootId || current.connectionId !== owner.connectionId) {
        if (retry) throw unknownOutcome();
        unavailable("The desktop or Agent service changed. Refresh state before making a new decision.");
      }
      // An accepted effect can remove the pending request or change the turn.
      // An explicit retry must still reach the ledger with the original id,
      // not guess a new command from the changed state. The gateway rechecks
      // ownership and capability if that id was never admitted.
      if (!retry) available(current.state, current.features);
    }, this.now, { bootId: owner.bootId, connectionId: owner.connectionId });
  }

  /** Restoring never admits a new effect or allocates a replacement id. */
  restore(record: PhoneCommandCheckpoint): PhoneCommand<unknown> {
    const value = readPhoneCommand(record);
    return new PhoneCommand(value.method, JSON.parse(value.encodedParams) as Record<string, unknown>, value.id, this.gateway, () => {
      const current = this.ready();
      if (current.bootId !== value.owner.bootId || current.connectionId !== value.owner.connectionId) throw unknownOutcome();
    }, this.now, value.owner, { firstSentAt: value.firstSentAt!, unknown: value.unknown });
  }
}

/** Composer v1 compatibility: the shared decoder accepts only these methods. */
export function readComposerCommand(raw: unknown): PhoneCommandCheckpoint {
  const value = readPhoneCommand(raw);
  if (value.method !== "turn.start" && value.method !== "turn.steer") throw new Error("Invalid saved composer command.");
  return value;
}

/** Typed commands for the native UI; the desktop still owns final admission. */
export class PhoneActions {
  private readonly commands: PhoneCommandFactory;
  constructor(gateway: Pick<Gateway, "rpc">, observe: () => PhoneActionObservation,
    requestId: () => string = newRequestId, now: () => number = Date.now) {
    this.commands = new PhoneCommandFactory(gateway, observe, requestId, now);
  }

  private ready(): ReadyObservation { return this.commands.ready(); }
  restoreComposer(record: PhoneCommandCheckpoint): PhoneCommand<unknown> { return this.commands.restore(readComposerCommand(record)); }
  restoreCommand(record: PhoneCommandCheckpoint): PhoneCommand<unknown> { return this.commands.restore(record); }
  private command<T>(method: Method, params: Record<string, unknown>, owner: ReadyObservation, available: (state: PhoneState, features: readonly PhoneFeature[]) => void): PhoneCommand<T> {
    return this.commands.prepare(method, params, owner, available);
  }
  private session(state: PhoneState, sessionId: string) {
    return state.catalog?.sessions.find((session) => session.sessionId === sessionId)
      ?? unavailable("This conversation is unavailable. Refresh the conversation list.");
  }

  prepareStart(sessionId: string, prompt: string, attachments: readonly PhoneImageAttachment[] = []): PhoneCommand<StartTurnResponse> {
    const owner = this.ready();
    const images = phoneImages(attachments);
    const words = images.length ? prompt.trim() : this.words(prompt);
    return this.command("turn.start", { sessionId, prompt: words, ...(images.length ? { attachments: images } : {}) }, owner, (state) => {
      const session = this.session(state, sessionId);
      if (!session.actions.start.available || session.activeTurnId) unavailable(session.actions.start.reason ?? "This conversation is not ready for a new turn.");
    });
  }

  prepareSteer(sessionId: string, turnId: string, prompt: string): PhoneCommand<SteerTurnResponse> {
    const owner = this.ready();
    return this.command("turn.steer", { sessionId, turnId, prompt: this.words(prompt) }, owner, (state) => this.turn(state, sessionId, turnId, "steer"));
  }

  prepareCancel(sessionId: string, turnId: string): PhoneCommand<CancelTurnResponse> {
    const owner = this.ready();
    return this.command("turn.cancel", { sessionId, turnId }, owner, (state) => this.turn(state, sessionId, turnId, "cancel"));
  }

  private turn(state: PhoneState, sessionId: string, turnId: string, action: "steer" | "cancel"): void {
    const session = this.session(state, sessionId);
    if (!turnId || session.activeTurnId !== turnId || !session.actions[action].available) unavailable(session.actions[action].reason ?? "This action is not available for the observed turn.");
  }

  prepareApproval(requestId: string, response: ApprovalResponse): PhoneCommand<{ answered: true }> {
    return this.decision("approval", requestId, response);
  }

  prepareInput(requestId: string, response: UserInputResponse): PhoneCommand<{ answered: true }> {
    return this.decision("input", requestId, response);
  }

  private decision(kind: "approval" | "input", requestId: string, response: ApprovalResponse | UserInputResponse): PhoneCommand<{ answered: true }> {
    const owner = this.ready();
    return this.command(`${kind}.respond`, { requestId, response }, owner, (state) => {
      if (!state.pending.some((entry) => entry.kind === kind && entry.requestId === requestId)) unavailable("This request is no longer pending.");
    });
  }

  prepareTaskMessage(sessionId: string, taskId: string, prompt: string): PhoneCommand<SessionTaskControlResponse> {
    const owner = this.ready();
    return this.command("task.message", { sessionId, taskId, prompt: this.words(prompt) }, owner, (state) => this.task(state, sessionId, taskId, "message"));
  }

  prepareTaskStop(sessionId: string, taskId: string): PhoneCommand<SessionTaskControlResponse> {
    const owner = this.ready();
    return this.command("task.stop", { sessionId, taskId }, owner, (state) => this.task(state, sessionId, taskId, "stop"));
  }

  /** Use the revision displayed with the stop control, not a newly sampled one. */
  prepareWorkflowStop(runId: string, workflowRevision: number): PhoneCommand<{ accepted: true }> {
    const owner = this.ready();
    return this.command("workflow.stop", { runId, workflowRevision }, owner, (state, features) => {
      if (!features.includes("workflows")) unavailable("This desktop does not offer phone workflows.");
      const workflows = state.workflows;
      if (!workflows.observing) unavailable(workflows.unavailableReason ?? "The desktop workbench is not observing workflows.");
      if (!Number.isSafeInteger(workflowRevision) || workflowRevision < 0 || workflows.revision !== workflowRevision) {
        unavailable("The workflow changed. Refresh its state before deciding to stop it.");
      }
      const run = workflows.runs.find((run) => run.id === runId);
      if (!run?.canStop || !["ready_to_send", "running"].includes(run.status)) {
        unavailable(run?.stopReason ?? "This workflow is not observed as stoppable.");
      }
    });
  }

  /** A name of the person's own for a conversation, as a rename on the desktop gives. */
  prepareRename(sessionId: string, title: string): PhoneCommand<{ accepted: true }> {
    const owner = this.ready();
    const words = title.trim();
    if (!words) unavailable("Enter a name before saving.");
    return this.command("session.update", { sessionId, title: words }, owner, (state, features) => this.manage(state, features, sessionId));
  }

  prepareFavorite(sessionId: string, favorite: boolean): PhoneCommand<{ accepted: true }> {
    const owner = this.ready();
    return this.command("session.update", { sessionId, favorite }, owner, (state, features) => this.manage(state, features, sessionId));
  }

  prepareArchive(sessionId: string, archived: boolean): PhoneCommand<{ accepted: true }> {
    const owner = this.ready();
    return this.command("session.update", { sessionId, archived }, owner, (state, features) => this.manage(state, features, sessionId));
  }

  /** Synchord's record of the conversation, as the desktop's Delete removes it. */
  prepareDelete(sessionId: string): PhoneCommand<{ deleted: boolean }> {
    const owner = this.ready();
    return this.command("session.delete", { sessionId }, owner, (state, features) => this.manage(state, features, sessionId));
  }

  /**
   * A collaboration run's presses, as the desktop's Collaboration tab has
   * them; its service decides what each may do and refuses the rest. A stop names a member to stop that one alone.
   */
  prepareRun(method: "run.stop" | "run.judge" | "run.resume" | "run.retryReview" | "run.discard", runId: string, memberId?: string): PhoneCommand<PhoneRunAck> {
    const owner = this.ready();
    return this.command(method, { runId, ...(method === "run.stop" && memberId ? { memberId } : {}) }, owner, (state, features) => { this.run(state, features, runId); });
  }

  /** One member's version into the desktop's folder, as its Adopt does. */
  prepareRunAdopt(runId: string, memberId: string): PhoneCommand<PhoneRunAck> {
    const owner = this.ready();
    return this.command("run.adopt", { runId, memberId }, owner, (state, features) => { this.run(state, features, runId); });
  }

  /**
   * The next speaker of a discussion, with the person's line if any. Its
   * request identity is made once here and kept with the command, so a retry
   * is the same press (`run.speak` is idempotent on it).
   */
  prepareRunSpeak(runId: string, memberId: string, message: string): PhoneCommand<PhoneRunAck> {
    const owner = this.ready();
    return this.command("run.speak", { runId, memberId, requestId: newRequestId(), message: message.trim() || null }, owner, (state, features) => {
      const run = this.run(state, features, runId);
      if (run.kind !== "discussion" || run.status !== "running" || run.discussion?.speakingMemberId) unavailable("Someone is speaking, or the discussion is not waiting for a choice.");
    });
  }

  private run(state: PhoneState, features: readonly PhoneFeature[], runId: string) {
    if (!features.includes("runs")) unavailable("This desktop does not offer collaboration on the phone. Update Synchord on the desktop.");
    if (!state.runs?.observing) unavailable(state.runs?.unavailableReason ?? "The desktop is not following its collaboration runs.");
    return state.runs.runs.find((run) => run.runId === runId) ?? unavailable("This collaboration run is no longer listed. Refresh.");
  }

  private manage(state: PhoneState, features: readonly PhoneFeature[], sessionId: string): void {
    if (!features.includes("manage")) unavailable("This desktop does not let the phone change its conversations. Update Synchord on the desktop.");
    this.session(state, sessionId);
  }

  private task(state: PhoneState, sessionId: string, taskId: string, action: "message" | "stop"): void {
    const tasks = state.tasks?.find((group) => group.sessionId === sessionId)?.tasks;
    if (!this.session(state, sessionId).live || !tasks?.observing) unavailable("This conversation's tasks are not currently observed.");
    const available = action === "stop" ? tasks.liveBackground.some((task) => task.id === taskId)
      : tasks.items.some((task) => task.id === taskId && task.acceptsMessages);
    if (!available) unavailable(action === "stop" ? "This task is not observed as running." : "This task is not observed as accepting messages.");
  }

  private words(prompt: string): string {
    const words = prompt.trim();
    if (!words) unavailable("Enter a message before sending.");
    return words;
  }
}
