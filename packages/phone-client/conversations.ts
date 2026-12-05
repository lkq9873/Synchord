import type { SessionConfigOption } from "../../apps/desktop/src/generated/SessionConfigOption";
import type { SessionEvent } from "../../apps/desktop/src/generated/SessionEvent";
import type { SessionQuota } from "../../apps/desktop/src/generated/SessionQuota";
import type { PhoneAgent, PhoneConfigureParams, PhoneCreateSessionParams, PhoneSessionView, PhoneState } from "../../apps/desktop/src/phoneContract";
import { effortsFor } from "./conversationChoices";
import { Gateway, newRequestId, PhoneRpcError } from "./gateway";
import { PhoneActionUnavailable, PhoneCommandFactory, type PhoneActionObservation, type PhoneCommand } from "./operations";

type Cached<T> = { generation: number; value: T };
type Settings = { seq: number; options: SessionConfigOption[]; unavailableReason?: string };
function unavailable(message: string): never { throw new PhoneActionUnavailable(message); }
const copy = <T,>(value: T): T => JSON.parse(JSON.stringify(value)) as T;

/** Verified metadata and immutable creation/configuration intents, without UI. */
export class PhoneConversations {
  private readonly commands: PhoneCommandFactory;
  // Each folder's side's Agents ("" for the list asked without a folder).
  private agents = new Map<string, Cached<PhoneAgent[]>>();
  private agentReads = new Map<string, Cached<Promise<PhoneAgent[]>>>();
  // A desktop from before the folders' sides takes no folder: its one list then.
  private foldersRefused = false;
  private readonly settingReads = new Map<string, Cached<Promise<SessionConfigOption[]>>>();
  private readonly configurations = new Map<string, Cached<Settings>>();
  private readonly configEvents = new Map<string, Cached<Settings>>();
  private readonly quotas = new Map<string, Cached<SessionQuota | null>>();
  private readonly quotaReads = new Map<string, Cached<Promise<SessionQuota | null>>>();

  constructor(gateway: Pick<Gateway, "rpc">, private readonly reads: Pick<Gateway, "rpc">,
    observe: () => PhoneActionObservation, private readonly generation: () => number,
    requestId: () => string = newRequestId, private readonly changed: () => void = () => undefined) {
    this.commands = new PhoneCommandFactory(gateway, observe, requestId);
  }

  /** Prior-connection metadata never admits an action; read it again on resume. */
  invalidate(): void {
    this.agents.clear(); this.agentReads.clear(); this.foldersRefused = false;
    this.settingReads.clear(); this.configurations.clear(); this.configEvents.clear();
    this.quotas.clear(); this.quotaReads.clear();
  }

  /**
   * Same-generation concurrent reads share work; no automatic model
   * discovery. `workspacePath`: the Agents of the side that folder runs on,
   * for a new conversation there (no side is the default); a
   * desktop from before that refuses the folder and is asked for its one list.
   */
  loadAgents(workspacePath?: string): Promise<PhoneAgent[]> {
    try {
      this.commands.ready();
      const generation = this.generation();
      const key = workspacePath && !this.foldersRefused ? workspacePath : "";
      const pending = this.agentReads.get(key);
      if (pending?.generation === generation) return pending.value;
      const ask = (params: Record<string, unknown>) => this.reads.rpc<{ agents: PhoneAgent[] }>("agent.list", params);
      const reply = key
        ? ask({ workspacePath: key }).catch((cause: unknown) => {
          if (!(cause instanceof PhoneRpcError) || cause.code !== -32602) throw cause;
          this.foldersRefused = true;
          return ask({});
        })
        : ask({});
      const promise = reply.then((answer) => {
        this.check(generation);
        if (!Array.isArray(answer?.agents)) throw new Error("The desktop returned an invalid Agent catalog.");
        const value = copy(answer.agents);
        this.agents.set(this.foldersRefused ? "" : key, { generation, value }); this.changed(); this.check(generation);
        return copy(value);
      }).finally(() => { if (this.agentReads.get(key)?.value === promise) this.agentReads.delete(key); });
      this.agentReads.set(key, { generation, value: promise }); return promise;
    } catch (cause) { return Promise.reject(cause); }
  }

  /** The Agents read for that folder's side, else the list read without a folder. */
  agentCatalog(workspacePath?: string): PhoneAgent[] | undefined {
    const generation = this.generation();
    const forFolder = workspacePath && !this.foldersRefused ? this.agents.get(workspacePath) : undefined;
    const cached = forFolder?.generation === generation ? forFolder : this.agents.get("");
    return cached?.generation === generation ? copy(cached.value) : undefined;
  }

  loadSettings(sessionId: string): Promise<SessionConfigOption[]> {
    try {
      const owner = this.commands.ready();
      this.session(owner.state, sessionId);
      const generation = this.generation(), pending = this.settingReads.get(sessionId);
      if (pending?.generation === generation) return pending.value;
      const promise = this.reads.rpc<PhoneSessionView>("session.inspect", { sessionId }).then((view) => {
        this.check(generation);
        if (view?.session?.sessionId !== sessionId || !Array.isArray(view.snapshot?.configOptions) || !Number.isSafeInteger(view.snapshot.seq) || view.snapshot.seq < 0) {
          throw new Error("The desktop returned invalid conversation settings.");
        }
        let value: Settings = { seq: view.snapshot.seq, options: copy(view.snapshot.configOptions), unavailableReason: view.unavailableReason };
        for (const observed of [this.configEvents.get(sessionId), this.configurations.get(sessionId)]) {
          if (observed?.generation === generation && observed.value.seq > value.seq) value = { ...value, ...observed.value };
        }
        this.configurations.set(sessionId, { generation, value }); this.changed(); this.check(generation);
        return copy(value.options);
      }).finally(() => { if (this.settingReads.get(sessionId)?.value === promise) this.settingReads.delete(sessionId); });
      this.settingReads.set(sessionId, { generation, value: promise }); return promise;
    } catch (cause) { return Promise.reject(cause); }
  }

  /**
   * The conversation's allowance as its Agent last reported it to the desktop
   * (`session.quota`, read-only); `refresh` asks the Agent again, with no model
   * turn. Null: the desktop has no reading for it, which is not zero use.
   */
  loadQuota(sessionId: string, refresh = false): Promise<SessionQuota | null> {
    try {
      const owner = this.commands.ready();
      this.session(owner.state, sessionId);
      const generation = this.generation(), pending = this.quotaReads.get(sessionId);
      if (pending?.generation === generation && !refresh) return pending.value;
      const promise = this.reads.rpc<{ quota: SessionQuota | null }>("session.quota", refresh ? { sessionId, refresh: true } : { sessionId }).then((reply) => {
        this.check(generation);
        const value = reply?.quota ?? null;
        if (value !== null && (!Array.isArray(value.windows) || !Number.isSafeInteger(value.revision))) throw new Error("The desktop returned an invalid allowance.");
        const known = this.quotas.get(sessionId);
        // An older reading in flight never replaces a newer one.
        if (!(known?.generation === generation && known.value && value && known.value.revision > value.revision)) {
          this.quotas.set(sessionId, { generation, value: copy(value) }); this.changed();
        }
        this.check(generation);
        return copy(this.quotas.get(sessionId)!.value);
      }).finally(() => { if (this.quotaReads.get(sessionId)?.value === promise) this.quotaReads.delete(sessionId); });
      this.quotaReads.set(sessionId, { generation, value: promise }); return promise;
    } catch (cause) { return Promise.reject(cause); }
  }

  quota(sessionId: string): SessionQuota | null | undefined {
    const cached = this.quotas.get(sessionId);
    return cached?.generation === this.generation() ? copy(cached.value) : undefined;
  }

  settings(sessionId: string): SessionConfigOption[] | undefined {
    const cached = this.configurations.get(sessionId);
    return cached?.generation === this.generation() ? copy(cached.value.options) : undefined;
  }

  /** Called only for verified watched events. An older replay cannot replace it. */
  observeEvent(event: SessionEvent): void {
    if (event.event.type !== "config_options_changed") return;
    const generation = this.generation(), previous = this.configEvents.get(event.sessionId);
    if (previous?.generation === generation && previous.value.seq >= event.seq) return;
    const next = { generation, value: { seq: event.seq, options: copy(event.event.config_options) } };
    this.configEvents.set(event.sessionId, next);
    const inspected = this.configurations.get(event.sessionId);
    if (inspected?.generation === generation && event.seq > inspected.value.seq) {
      this.configurations.set(event.sessionId, { generation, value: { ...inspected.value, ...next.value } }); this.changed();
    }
  }

  prepareCreate(draft: PhoneCreateSessionParams): PhoneCommand<{ sessionId: string }> {
    const owner = this.commands.ready();
    // Empty form selections are omitted, preserving the Agent's own defaults.
    const model = this.optional(draft.model), reasoningEffort = this.optional(draft.reasoningEffort), permissionMode = this.optional(draft.permissionMode);
    const params: PhoneCreateSessionParams = { workspacePath: draft.workspacePath, agent: draft.agent,
      ...(model ? { model } : {}), ...(reasoningEffort ? { reasoningEffort } : {}), ...(permissionMode ? { permissionMode } : {}),
      ...(permissionMode && draft.acknowledged === true ? { acknowledged: true } : {}) };
    return this.commands.prepare("session.create", params, owner, (state) => this.creation(state, params));
  }

  prepareConfigure(sessionId: string, configId: PhoneConfigureParams["configId"], value: string): PhoneCommand<{ configId: string; value: string }> {
    const owner = this.commands.ready();
    const chosen = this.optional(value) ?? unavailable("Choose a setting before submitting it.");
    return this.commands.prepare("session.configure", { sessionId, configId, value: chosen }, owner, (state) => {
      const session = this.session(state, sessionId);
      if (session.runtime !== "ready" || session.activeTurnId) unavailable("Change this once the conversation is idle.");
      const blocked = this.configurations.get(sessionId);
      if (blocked?.generation === this.generation() && blocked.value.unavailableReason) unavailable(blocked.value.unavailableReason);
      const options = this.settings(sessionId) ?? unavailable("Read this connection's conversation settings again.");
      const option = options.find((candidate) => candidate.id === configId);
      if (!option || (configId !== "model" && configId !== "reasoning_effort")) unavailable("This conversation does not offer that setting.");
      if (option.changeBehavior !== "live") unavailable("This setting takes a new conversation.");
      if (option.choices.length > 0 && !option.choices.some((choice) => choice.value === chosen)) unavailable("This conversation does not offer that choice.");
    });
  }

  private check(generation: number): void {
    this.commands.ready();
    if (this.generation() !== generation) unavailable("The conversation connection changed. Read its choices again.");
  }

  private creation(state: PhoneState, params: PhoneCreateSessionParams): void {
    if (!state.catalog?.projects.some((project) => project.workspacePath === params.workspacePath)) unavailable("Choose a project the desktop already has.");
    const agent = this.agentCatalog(params.workspacePath)?.find((candidate) => candidate.id === params.agent)
      ?? unavailable("Read this connection's Agent choices again.");
    if (!agent.available) unavailable(`${agent.name} is not available on this computer.`);
    const model = params.model;
    if (model && (!agent.launch.model || (agent.id !== "muse" && agent.models.length > 0 && !agent.models.includes(model)
      && !agent.modelDetails?.some((row) => row.aliases?.includes(model))))) unavailable("This Agent does not offer that model.");
    if (params.reasoningEffort && (!agent.launch.reasoningEffort || !effortsFor(agent, params.model ?? "").includes(params.reasoningEffort))) {
      unavailable("This Agent does not offer that reasoning effort with this model.");
    }
    if (params.permissionMode) {
      if (!agent.launch.permissionMode || !agent.permissionModes.some((choice) => choice.value === params.permissionMode)) unavailable("This Agent does not offer that approval mode.");
      if (agent.dangerousPermissionModes.includes(params.permissionMode) && params.acknowledged !== true) unavailable("This approval mode acts without asking. Confirm it first.");
    }
  }

  private session(state: PhoneState, sessionId: string) {
    return state.catalog?.sessions.find((session) => session.sessionId === sessionId)
      ?? unavailable("This conversation is unavailable. Refresh the conversation list.");
  }

  private optional(value: string | undefined): string | undefined {
    if (value === undefined || value === "") return undefined;
    if (typeof value !== "string" || !value.trim() || /[\p{Cc}\p{Cs}]/u.test(value)) unavailable("Choose a valid model, effort or approval mode.");
    return value;
  }
}
