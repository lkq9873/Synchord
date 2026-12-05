import { describe, expect, it, vi } from "vitest";
import { PHONE_COMMAND_RETENTION_MS, type PhoneState } from "../phoneContract";
import { GatewayError, PhoneRpcError, RPC_ERRORS } from "../../../../packages/phone-client/gateway";
import { PhoneActions, PhoneActionUnavailable, type PhoneActionObservation } from "../../../../packages/phone-client/operations";

function client() {
  const state: PhoneState = { revision: 1, service: { connected: true, connectionId: "service-1" }, pending: [], tasks: [],
    workflows: { revision: 0, observing: false, runs: [] }, catalog: { projects: [], sessions: [{ sessionId: "session", title: "Conversation",
      workspaceRoot: "project", workspacePath: "/project", agent: "antigravity", agentVersion: "fixture", transport: "native",
      favorite: false, archived: false, createdAtUnixMs: 0, updatedAtUnixMs: 0, runtime: "ready", live: true,
      pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, steer: { available: false }, cancel: { available: false } } }] } };
  const observation: PhoneActionObservation = { foreground: true, socketOpen: true, socketGeneration: 1, stateGeneration: 1,
    bootstrapGeneration: 1, bootstrap: { bootId: "boot-1", features: ["operations"] }, state };
  let reply: (method: string, params: Record<string, unknown>) => unknown | Promise<unknown> = () => ({ turnId: "turn", accepted: true, cancelled: true, answered: true });
  const rpc = vi.fn(async (method: string, params: Record<string, unknown>, _id?: string): Promise<unknown> => await reply(method, params));
  let ids = 0, time = 1000;
  const gateway = { rpc: async <T,>(method: string, params: Record<string, unknown>, id?: string): Promise<T> => await rpc(method, params, id) as T };
  const actions = new PhoneActions(gateway, () => observation, () => `command-${++ids}`, () => time);
  return { actions, rpc, state, observation, session: state.catalog!.sessions[0],
    reply: (value: typeof reply) => { reply = value; }, time: (value: number) => { time = value; } };
}

describe("phone commands bound to one user intent", () => {
  it("restores a lost composer acknowledgement with the original immutable identity and no automatic replay", async () => {
    const f = client(), command = f.actions.prepareStart("session", "Original"); f.reply(() => { throw new TypeError("Lost"); });
    await expect(command.run()).rejects.toThrow(); const record = command.checkpoint(); f.time(1200);
    const restored = f.actions.restoreComposer(record); record.id = "replacement"; record.owner.bootId = "changed";
    expect(f.rpc).toHaveBeenCalledTimes(1); f.session.activeTurnId = "turn"; f.session.actions.start.available = false; f.reply(() => ({ turnId: "turn" }));
    await restored.run(); expect(f.rpc.mock.calls[1]).toEqual(["turn.start", { sessionId: "session", prompt: "Original" }, "command-1"]);
  });
  it("waits for durable preflight and checks admission again after it completes", async () => {
    const f = client(), command = f.actions.prepareStart("session", "Original");
    const save = vi.fn(async () => { expect(f.rpc).not.toHaveBeenCalled(); f.observation.foreground = false; });
    await expect(command.run(save)).rejects.toThrow(/Return/); expect(save).toHaveBeenCalledOnce(); expect(f.rpc).not.toHaveBeenCalled();
    f.observation.foreground = true; await command.run(async () => {}); expect(f.rpc.mock.calls[0][2]).toBe("command-1");
  });
  it("rejects restoring arbitrary methods, injected fields and mismatched encoding", async () => {
    const f = client(), command = f.actions.prepareStart("session", "Original"); f.reply(() => { throw new TypeError("Lost"); }); await expect(command.run()).rejects.toThrow();
    const record = command.checkpoint(); for (const invalid of [{ ...record, method: "approval.respond" }, { ...record, encodedParams: JSON.stringify({ sessionId: "session", prompt: "Original", token: "fixture-only" }) }, { ...record, encodedParams: ' {"sessionId":"session","prompt":"Original"}' }, { ...record, firstSentAt: undefined }]) expect(() => f.actions.restoreComposer(invalid as typeof record)).toThrow();
    expect(f.rpc).toHaveBeenCalledTimes(1);
  });

  it("binds photo-only starts and keeps the original image bytes on a lost-reply retry", async () => {
    const f = client(), image = { type: "image" as const, name: "photo.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" };
    const command = f.actions.prepareStart("session", "", [image]); image.name = "edited.png"; image.data_base64 = "aGk=";
    let lost = true; f.reply(() => { if (lost) { lost = false; throw new TypeError("Reply lost"); } return { turnId: "turn" }; });
    await expect(command.run()).rejects.toThrow("Reply lost"); await command.run();
    expect(f.rpc.mock.calls).toEqual([0, 1].map(() => ["turn.start", { sessionId: "session", prompt: "", attachments: [{ type: "image", name: "photo.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" }] }, "command-1"]));
  });
  it("coalesces concurrent presses and keeps a confirmed acknowledgement instead of executing again", async () => {
    const f = client(); let complete!: (value: unknown) => void;
    f.reply(() => new Promise((resolve) => { complete = resolve; }));
    const command = f.actions.prepareStart("session", "  Continue  ");
    const first = command.run(), second = command.run();
    expect(first).toBe(second);
    await Promise.resolve();
    expect(command.status).toBe("sending");
    complete({ turnId: "turn" });
    await expect(first).resolves.toEqual({ turnId: "turn" });
    await command.run();
    expect(f.rpc).toHaveBeenCalledExactlyOnceWith("turn.start", { sessionId: "session", prompt: "Continue" }, "command-1");
    expect(command.status).toBe("completed");
  });

  it("retries a lost acknowledgement with the same id, after the accepted operation changed live state", async () => {
    const f = client(); let lost = true;
    f.reply(() => { if (lost) { lost = false; throw new TypeError("Response lost"); } return { turnId: "turn" }; });
    const command = f.actions.prepareStart("session", "Continue");
    await expect(command.run()).rejects.toThrow("Response lost");
    expect(command.status).toBe("retryable");
    Object.assign(f.session, { activeTurnId: "turn", runtime: "running", actions: { ...f.session.actions, start: { available: false } } });
    Object.assign(f.observation, { socketGeneration: 2, stateGeneration: 2, bootstrapGeneration: 2 });
    await expect(command.run()).resolves.toEqual({ turnId: "turn" });
    expect(f.rpc.mock.calls.map((call) => call[2])).toEqual(["command-1", "command-1"]);
    expect(() => f.actions.prepareStart("session", "Continue")).toThrow(PhoneActionUnavailable);
  });

  it("binds a deep copy of an answer, so later form edits cannot change its first submission or retry", async () => {
    const f = client();
    f.state.pending = [{ kind: "input", requestId: "question-1", request: { sessionId: "session", inputId: "raw-question", title: "Question", fields: [] } }];
    const response = { action: "accept" as const, values: { choice: ["original"] } };
    const command = f.actions.prepareInput("question-1", response);
    response.values.choice[0] = "edited";
    let lost = true;
    const sent: unknown[] = [];
    f.reply((_method, params) => {
      sent.push(JSON.parse(JSON.stringify(params)));
      (params.response as typeof response).values.choice[0] = "transport mutation";
      if (lost) { lost = false; throw new TypeError("Network lost"); }
      return { answered: true };
    });
    await expect(command.run()).rejects.toThrow();
    f.state.pending = [];
    await expect(command.run()).resolves.toEqual({ answered: true });
    // Each dispatch also receives its own copy, not the transport's previous mutation.
    expect(f.rpc.mock.calls.map((call) => call[2])).toEqual(["command-1", "command-1"]);
    expect(sent).toEqual([0, 1].map(() => ({ requestId: "question-1", response: { action: "accept", values: { choice: ["original"] } } })));
  });

  it.each(["background", "socket", "old state", "old bootstrap", "capability", "service", "catalog"])("refuses an action with %s unavailable", (missing) => {
    const f = client();
    if (missing === "background") f.observation.foreground = false;
    if (missing === "socket") f.observation.socketOpen = false;
    if (missing === "old state") f.observation.stateGeneration = 0;
    if (missing === "old bootstrap") f.observation.bootstrapGeneration = 0;
    if (missing === "capability") f.observation.bootstrap!.features = [];
    if (missing === "service") f.state.service.connected = false;
    if (missing === "catalog") f.state.catalog = null;
    expect(() => f.actions.prepareStart("session", "Continue")).toThrow(PhoneActionUnavailable);
    expect(f.rpc).not.toHaveBeenCalled();
  });

  it("rechecks a background transition just before dispatch and permits an explicit foreground retry", async () => {
    const f = client(), command = f.actions.prepareStart("session", "Continue");
    const sending = command.run(); f.observation.foreground = false;
    await expect(sending).rejects.toThrow(/Return to the app/);
    expect(f.rpc).not.toHaveBeenCalled(); expect(command.status).toBe("ready");
    f.observation.foreground = true;
    await expect(command.run()).resolves.toEqual({ turnId: "turn" });
  });

  it("never converts steering/stopping a finished turn into starting or stopping its replacement", async () => {
    const f = client();
    Object.assign(f.session, { activeTurnId: "old", runtime: "running", actions: { start: { available: false }, steer: { available: true }, cancel: { available: true } } });
    const steer = f.actions.prepareSteer("session", "old", "Change plan"), cancel = f.actions.prepareCancel("session", "old");
    f.session.activeTurnId = "replacement";
    await expect(steer.run()).rejects.toThrow(/observed turn/);
    await expect(cancel.run()).rejects.toThrow(/observed turn/);
    expect(f.rpc).not.toHaveBeenCalled();
  });

  it.each(["service", "boot"])("does not move a prepared or uncertain command to a different %s", async (changed) => {
    const f = client(), prepared = f.actions.prepareStart("session", "Prepared"), uncertain = f.actions.prepareStart("session", "Uncertain");
    f.reply(() => { throw new TypeError("Lost"); });
    await expect(uncertain.run()).rejects.toThrow("Lost");
    if (changed === "service") f.state.service.connectionId = "replacement";
    else f.observation.bootstrap!.bootId = "replacement";
    await expect(prepared.run()).rejects.toThrow(/changed/);
    await expect(uncertain.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(uncertain.status).toBe("unknown");
    await expect(uncertain.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(f.rpc).toHaveBeenCalledTimes(1);
  });

  it("answers only the broker request id, even if the Agent reuses its approval id", async () => {
    const f = client(), request = { sessionId: "session", turnId: "turn", approvalId: "reused", title: "Approve", options: [{ optionId: "allow", label: "Allow" }] };
    f.state.pending = [{ kind: "approval", requestId: "first", request }];
    const command = f.actions.prepareApproval("first", { optionId: "allow" });
    f.state.pending = [{ kind: "approval", requestId: "second", request }];
    await expect(command.run()).rejects.toThrow(/no longer pending/);
    expect(() => f.actions.prepareInput("second", { action: "accept", values: {} })).toThrow(/no longer pending/);
    expect(f.rpc).not.toHaveBeenCalled();
  });

  it("messages an observed completed/stopped task but stops only the authoritative live set", async () => {
    const f = client();
    f.state.tasks = [{ sessionId: "session", tasks: { observing: true, liveBackground: [],
      items: [{ id: "child", description: "Worker", ambient: false, status: "completed", acceptsMessages: true }] } }];
    for (const status of ["completed", "stopped"]) {
      f.state.tasks[0].tasks!.items[0].status = status;
      await expect(f.actions.prepareTaskMessage("session", "child", "Continue").run()).resolves.toEqual({ accepted: true });
      expect(() => f.actions.prepareTaskStop("session", "child")).toThrow(/not observed as running/);
    }
    f.state.tasks[0].tasks!.liveBackground = [{ id: "child", description: "Worker", ambient: false }];
    await expect(f.actions.prepareTaskStop("session", "child").run()).resolves.toEqual({ accepted: true });
    f.state.tasks[0].tasks!.observing = false;
    expect(() => f.actions.prepareTaskMessage("session", "child", "Continue")).toThrow(/not currently observed/);
    expect(() => f.actions.prepareTaskStop("session", "child")).toThrow(/not currently observed/);
    expect(() => f.actions.prepareTaskMessage("other-session", "child", "Continue")).toThrow(/unavailable/);
  });

  it.each([
    [new PhoneRpcError(RPC_ERRORS.outcomeUnknown, "Unknown"), "unknown"],
    [new PhoneRpcError(-32602, "Invalid answer"), "refused"],
    [new GatewayError(401, "unauthorized", "Revoked"), "refused"],
  ])("retains a terminal refusal/unknown outcome without submitting a new id: %s", async (cause, status) => {
    const f = client(); f.reply(() => { throw cause; });
    const command = f.actions.prepareStart("session", "Continue");
    await expect(command.run()).rejects.toBe(cause);
    await expect(command.run()).rejects.toBe(cause);
    expect(command.status).toBe(status); expect(f.rpc).toHaveBeenCalledTimes(1);
  });

  it("preserves a negative acknowledgement and treats a malformed acknowledgement as unknown", async () => {
    const f = client(); Object.assign(f.session, { activeTurnId: "turn", actions: { ...f.session.actions, steer: { available: true } } });
    f.reply(() => ({ accepted: false }));
    const refused = f.actions.prepareSteer("session", "turn", "Change");
    await expect(refused.run()).resolves.toEqual({ accepted: false });
    expect(refused.status).toBe("completed");
    f.reply(() => ({ inventedSuccess: true }));
    const malformed = f.actions.prepareSteer("session", "turn", "Change");
    await expect(malformed.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    await expect(malformed.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(malformed.status).toBe("unknown"); expect(f.rpc).toHaveBeenCalledTimes(2);
  });

  it.each([1000 + PHONE_COMMAND_RETENTION_MS, 999])("refuses an uncertain retry outside ledger retention or after clock rollback (%s)", async (now) => {
    const f = client(); f.reply(() => { throw new TypeError("Response lost"); });
    const command = f.actions.prepareStart("session", "Continue");
    await expect(command.run()).rejects.toThrow("Response lost");
    f.time(now);
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(command.status).toBe("unknown"); expect(f.rpc).toHaveBeenCalledTimes(1);
  });
});

function workflows() {
  const f = client(); f.observation.bootstrap!.features.push("workflows");
  f.state.workflows = { revision: 7, observing: true, runs: [{ id: "run", name: "Review", updatedAtUnixMs: 1,
    status: "running", currentStepIndex: 0, steps: [{ id: "review", role: "review", sessionId: "session", status: "running", turnId: "turn" }], canStop: true }] };
  return f;
}

describe("workflow stop intents", () => {
  it("stops the exact published workflow through the renderer handshake", async () => {
    const f = workflows();
    await expect(f.actions.prepareWorkflowStop("run", 7).run()).resolves.toEqual({ accepted: true });
    expect(f.rpc).toHaveBeenCalledExactlyOnceWith("workflow.stop", { runId: "run", workflowRevision: 7 }, "command-1");
    expect(() => f.actions.prepareWorkflowStop("other", 7)).toThrow(/stoppable/);
  });

  it.each([-1, 6, 8, NaN, Number.MAX_SAFE_INTEGER + 1])("refuses a stale/invalid displayed revision (%s)", (revision) => {
    const f = workflows();
    expect(() => f.actions.prepareWorkflowStop("run", revision)).toThrow(/workflow changed/);
    expect(f.rpc).not.toHaveBeenCalled();
  });

  it("rechecks feature, observation, revision and stoppability before dispatch", async () => {
    for (const change of ["feature", "observation", "revision", "run"]) {
      const f = workflows(), command = f.actions.prepareWorkflowStop("run", 7);
      if (change === "feature") f.observation.bootstrap!.features = ["operations"];
      if (change === "observation") f.state.workflows.observing = false;
      if (change === "revision") f.state.workflows.revision++;
      if (change === "run") f.state.workflows.runs[0].canStop = false;
      expect(() => f.actions.prepareWorkflowStop("run", 7)).toThrow(PhoneActionUnavailable);
      await expect(command.run()).rejects.toBeInstanceOf(PhoneActionUnavailable);
      expect(f.rpc).not.toHaveBeenCalled();
    }
  });

  it("retrieves the same uncertain stop after its workflow disappears", async () => {
    const f = workflows(); let lost = true;
    f.reply(() => { if (lost) { lost = false; throw new TypeError("Reply lost"); } return { accepted: true }; });
    const command = f.actions.prepareWorkflowStop("run", 7);
    await expect(command.run()).rejects.toThrow(/Reply lost/);
    f.state.workflows = { revision: 8, observing: false, runs: [] };
    f.observation.bootstrap!.features = ["operations"];
    await expect(command.run()).resolves.toEqual({ accepted: true });
    expect(f.rpc.mock.calls).toEqual([
      ["workflow.stop", { runId: "run", workflowRevision: 7 }, "command-1"],
      ["workflow.stop", { runId: "run", workflowRevision: 7 }, "command-1"],
    ]);
  });

  it("treats an unconfirmed renderer acknowledgement as terminal uncertainty", async () => {
    const f = workflows(); f.reply(() => ({ accepted: false }));
    const command = f.actions.prepareWorkflowStop("run", 7);
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(command.status).toBe("unknown"); expect(f.rpc).toHaveBeenCalledTimes(1);
  });
});
