import { randomUUID } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import { PhoneActions, type PhoneActionObservation } from "../../../../../packages/phone-client/operations";
import { Gateway, RPC_ERRORS } from "../../../../../packages/phone-client/gateway";
import { pinnedFetch } from "../../../../../packages/phone-client/nativeAuthority";
import { PhoneSocket } from "../../../../../packages/phone-client/socket";
import { loopbackTransport } from "./testNativeClient";
import { approval, gatewayFixture, input, ORIGIN } from "./testOperations";

const closers: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0).reverse()) await close(); });

/** A native-style pinned client, driven by actual HTTP and WebSocket frames. */
async function client() {
  const fixture = await gatewayFixture(); closers.push(fixture.close);
  const transport = loopbackTransport(fixture.port);
  let lose: string | undefined;
  const gateway = new Gateway(fixture.token, pinnedFetch(ORIGIN, async (url, init) => {
    const response = await transport(url, init);
    if (lose && String(url).endsWith("/rpc") && JSON.parse(String(init?.body)).method === lose) {
      lose = undefined; throw new TypeError("Response lost after desktop acceptance");
    }
    return response;
  }), randomUUID);
  const observation: PhoneActionObservation = { foreground: true, socketOpen: false, socketGeneration: 0 };
  const socket = new PhoneSocket(gateway, {
    status: (status) => {
      observation.socketOpen = status === "open";
      observation.socketGeneration = socket.generation;
      if (status !== "open") return;
      const generation = socket.generation;
      void gateway.bootstrap().then((bootstrap) => {
        if (socket.open && socket.generation === generation) {
          observation.bootstrap = bootstrap; observation.bootstrapGeneration = generation;
        }
      }).catch(() => undefined);
    },
    state: (state) => { observation.state = state; observation.stateGeneration = socket.generation; },
    event: () => undefined, request: () => undefined, dismiss: () => undefined,
  }, (url, protocols) => {
    expect(new URL(url).origin).toBe(ORIGIN.replace("https:", "wss:"));
    // Only this fixture substitutes loopback transport. Production uses RN's
    // Origin-aware native factory against the pinned HTTPS/WSS authority.
    return new WebSocket(`ws://127.0.0.1:${fixture.port}${new URL(url).pathname}`, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]);
  }, ORIGIN, randomUUID);
  closers.push(() => socket.stop()); socket.start();
  await expect.poll(() => observation.state?.catalog?.sessions.length).toBe(1);
  await expect.poll(() => observation.bootstrapGeneration).toBe(socket.generation);
  const actions = new PhoneActions(gateway, () => observation, randomUUID);
  let seq = 0;
  const refresh = () => fixture.service.emit({ jsonrpc: "2.0", method: "session.event", params: {
    event: { sessionId: "session", seq: ++seq, event: { type: "tasks_changed", tasks: fixture.service.sessions[0].tasks } },
  } });
  return { fixture, gateway, observation, actions, socket, refresh, lose: (method: string) => { lose = method; } };
}

describe("native phone actions through the desktop gateway", () => {

  it("reconstructs a serialized photo-send intent and retrieves its ledger receipt without a second Agent effect", async () => {
    const f = await client();
    f.fixture.service.override((method) => method === "session.inspect" ? { session: f.fixture.service.sessions[0], snapshot: { ...f.fixture.service.snapshot(), acceptsImagePrompts: true } } : undefined);
    const photo = { type: "image" as const, name: "写真.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" };
    let encoded: string | undefined;
    const first = f.actions.prepareStart("session", "", [photo]); f.lose("turn.start");
    await expect(first.run(async (record) => { encoded = JSON.stringify(record); })).rejects.toThrow(/Response lost/);
    await expect.poll(() => f.observation.state?.catalog?.sessions[0].activeTurnId).toBe("turn");
    const original = JSON.parse(encoded!);
    const second = new PhoneActions(f.gateway, () => f.observation, randomUUID).restoreComposer(original);
    expect(second.id).toBe(first.id); expect(second.status).toBe("retryable");
    expect(f.fixture.service.sent.filter((frame) => frame.method === "turn.start")).toHaveLength(1);
    await expect(second.run(async (record) => { expect(record).toEqual(original); })).resolves.toEqual({ turnId: "turn" });
    const frames = f.fixture.service.sent.filter((frame) => frame.method === "turn.start");
    expect(frames).toHaveLength(1); expect(frames[0].params).toEqual({ sessionId: "session", prompt: "", attachments: [photo] });
  });

  it("recovers a lost start acknowledgement once, then steers and stops only that live turn", async () => {
    const f = await client(); f.lose("turn.start");
    const start = f.actions.prepareStart("session", "Fixture only");
    await expect(start.run()).rejects.toThrow(/Response lost/);
    await expect.poll(() => f.observation.state?.catalog?.sessions[0].activeTurnId).toBe("turn");
    await expect(start.run()).resolves.toEqual({ turnId: "turn" });
    await expect(f.actions.prepareSteer("session", "turn", "Short correction").run()).resolves.toEqual({ accepted: true });
    await expect(f.actions.prepareCancel("session", "turn").run()).resolves.toEqual({ cancelled: true });
    const frames = f.fixture.service.sent.filter((frame) => ["turn.start", "turn.steer", "turn.cancel"].includes(frame.method));
    expect(frames.map((frame) => frame.method)).toEqual(["turn.start", "turn.steer", "turn.cancel"]);
    expect(frames[1].params.turnId).toBe("turn"); expect(frames[2].params.turnId).toBe("turn");
  });

  it("sends photo-only content once and retries its original bytes after losing the HTTP reply", async () => {
    const f = await client();
    f.fixture.service.override((method) => method === "session.inspect"
      ? { session: f.fixture.service.sessions[0], snapshot: { ...f.fixture.service.snapshot(), acceptsImagePrompts: true } } : undefined);
    const photo = { type: "image" as const, name: "写真.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" };
    const start = f.actions.prepareStart("session", "", [photo]);
    photo.name = "changed.png"; photo.data_base64 = "AAAA";
    f.lose("turn.start");
    await expect(start.run()).rejects.toThrow(/Response lost/);
    await expect.poll(() => f.observation.state?.catalog?.sessions[0].activeTurnId).toBe("turn");
    await expect(start.run()).resolves.toEqual({ turnId: "turn" });
    const frames = f.fixture.service.sent.filter((frame) => frame.method === "turn.start");
    expect(frames).toHaveLength(1);
    expect(frames[0].params).toEqual({ sessionId: "session", prompt: "", attachments: [
      { type: "image", name: "写真.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" },
    ] });
  });

  it("rechecks image support on the desktop before starting a turn", async () => {
    const f = await client(); let accepts = true;
    f.fixture.service.override((method) => method === "session.inspect"
      ? { session: f.fixture.service.sessions[0], snapshot: { ...f.fixture.service.snapshot(), acceptsImagePrompts: accepts } } : undefined);
    const photo = { type: "image" as const, name: "写真.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" };
    const inspected = await f.gateway.rpc<{ snapshot: { acceptsImagePrompts: boolean } }>("session.inspect", { sessionId: "session" });
    expect(inspected.snapshot.acceptsImagePrompts).toBe(true);
    const command = f.actions.prepareStart("session", "Fixture only", [photo]);
    accepts = false;
    await expect(command.run()).rejects.toMatchObject({ code: -32602 });
    expect(command.status).toBe("refused");
    expect(f.fixture.service.sent.some((frame) => frame.method === "turn.start")).toBe(false);
  });

  it("refuses an approval already answered on desktop, even when the Agent reuses both raw ids", async () => {
    const f = await client();
    f.fixture.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    await expect.poll(() => f.observation.state?.pending.length).toBe(1);
    const first = f.observation.state!.pending[0].requestId;
    const old = f.actions.prepareApproval(first, { optionId: "allow" });
    f.fixture.service.bridge.respond(71, { optionId: "allow" });
    f.fixture.service.emit({ jsonrpc: "2.0", id: 71, method: "approval.request", params: approval });
    await expect.poll(() => {
      const requestId = f.observation.state?.pending[0]?.requestId;
      return !!requestId && requestId !== first;
    }).toBe(true);
    const second = f.observation.state!.pending[0].requestId;
    await expect(old.run()).rejects.toThrow(/no longer pending/);
    expect(f.fixture.service.bridge.getPendingRequests().requests[0].requestId).toBe(second);
    await expect(f.actions.prepareApproval(second, { optionId: "allow" }).run()).resolves.toEqual({ answered: true });
    expect(f.fixture.service.sent.filter((frame) => frame.id === 71 && !frame.method)).toHaveLength(2);
  });

  it("recovers a claimed decision's lost acknowledgement and lets a rejected question be corrected explicitly", async () => {
    const f = await client();
    f.fixture.service.emit({ jsonrpc: "2.0", id: 72, method: "approval.request", params: approval });
    await expect.poll(() => f.observation.state?.pending.length).toBe(1);
    const answer = f.actions.prepareApproval(f.observation.state!.pending[0].requestId, { optionId: "feedback", feedback: "Use the fixture" });
    f.lose("approval.respond");
    await expect(answer.run()).rejects.toThrow(/Response lost/);
    await expect.poll(() => f.observation.state?.pending.length).toBe(0);
    await expect(answer.run()).resolves.toEqual({ answered: true });
    expect(f.fixture.service.sent.filter((frame) => frame.id === 72 && !frame.method)).toHaveLength(1);

    f.fixture.service.emit({ jsonrpc: "2.0", id: 73, method: "input.request", params: input });
    await expect.poll(() => f.observation.state?.pending.length).toBe(1);
    const requestId = f.observation.state!.pending[0].requestId;
    const invalid = f.actions.prepareInput(requestId, { action: "accept", values: { invented: "value" } });
    await expect(invalid.run()).rejects.toMatchObject({ code: -32602 });
    expect(invalid.status).toBe("refused");
    expect(f.fixture.service.bridge.getPendingRequests().requests[0].requestId).toBe(requestId);
    await expect(f.actions.prepareInput(requestId, { action: "accept", values: {}, clarification: "Continue briefly" }).run()).resolves.toEqual({ answered: true });
    expect(f.fixture.service.sent.find((frame) => frame.id === 73 && !frame.method).result).toEqual({ action: "accept", values: {}, clarification: "Continue briefly" });
  });

  it("recovers an answered approval from serialized storage after dismissal, without answering the Agent twice", async () => {
    const f = await client(); f.fixture.service.emit({ jsonrpc: "2.0", id: 72, method: "approval.request", params: approval });
    await expect.poll(() => f.observation.state?.pending.length).toBe(1);
    const requestId = f.observation.state!.pending[0].requestId;
    const original = f.actions.prepareApproval(requestId, { optionId: "feedback", feedback: "Use the owned fixture" }); f.lose("approval.respond");
    await expect(original.run()).rejects.toThrow(/Response lost/);
    const saved = JSON.parse(JSON.stringify(original.checkpoint()));
    await expect.poll(() => f.observation.state?.pending.length).toBe(0);
    const restored = f.actions.restoreCommand(saved); expect(restored.id).toBe(original.id);
    await expect(restored.run()).resolves.toEqual({ answered: true });
    expect(f.fixture.service.sent.filter((frame) => frame.id === 72 && !frame.method)).toHaveLength(1);
  });

  it("messages completed/stopped observed subagents, coalesces presses/retries and preserves a negative acknowledgement", async () => {
    const f = await client();
    const tasks = { observing: true, liveBackground: [] as Array<{ id: string; description: string; ambient: boolean }>,
      items: [{ id: "child", description: "Worker", ambient: false, status: "completed", acceptsMessages: true }] };
    f.fixture.service.sessions[0].tasks = tasks; f.refresh();
    await expect.poll(() => f.observation.state?.tasks?.[0].tasks?.items[0].status).toBe("completed");
    const command = f.actions.prepareTaskMessage("session", "child", "Continue briefly");
    f.lose("task.message");
    const one = command.run(), two = command.run(); expect(one).toBe(two);
    await expect(one).rejects.toThrow(/Response lost/);
    await expect(command.run()).resolves.toEqual({ accepted: true });
    tasks.items[0].status = "stopped"; f.refresh();
    await expect.poll(() => f.observation.state?.tasks?.[0].tasks?.items[0].status).toBe("stopped");
    f.fixture.service.override((method) => method === "task.message" ? { accepted: false } : undefined);
    await expect(f.actions.prepareTaskMessage("session", "child", "Another instruction").run()).resolves.toEqual({ accepted: false });
    expect(() => f.actions.prepareTaskStop("session", "child")).toThrow(/not observed as running/);
    tasks.liveBackground = [{ id: "child", description: "Worker", ambient: false }]; f.refresh();
    await expect.poll(() => f.observation.state?.tasks?.[0].tasks?.liveBackground.length).toBe(1);
    await expect(f.actions.prepareTaskStop("session", "child").run()).resolves.toEqual({ accepted: true });
    expect(f.fixture.service.sent.filter((frame) => frame.method === "task.message")).toHaveLength(2);
    expect(f.fixture.service.sent.some((frame) => ["session.open", "session.create", "turn.start"].includes(frame.method))).toBe(false);
  });

  it("keeps the gateway's unknown outcome terminal and blocks dispatch while paused or after service replacement", async () => {
    const f = await client();
    f.fixture.service.override((method) => method === "turn.start" ? { noAcknowledgement: true } : undefined);
    const unknown = f.actions.prepareStart("session", "Fixture only");
    await expect(unknown.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    await expect(unknown.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(unknown.status).toBe("unknown");
    expect(f.fixture.service.sent.filter((frame) => frame.method === "turn.start")).toHaveLength(1);
    const prepared = f.actions.prepareStart("session", "Do not send");
    f.observation.foreground = false;
    await expect(prepared.run()).rejects.toThrow(/Return to the app/);
    f.observation.foreground = true;
    const uncertain = f.actions.prepareStart("session", "Uncertain fixture only"); f.lose("turn.start");
    await expect(uncertain.run()).rejects.toThrow(/Response lost/);
    await f.fixture.service.bridge.disconnect(); await f.fixture.service.bridge.connect(undefined, "fixture-only");
    await expect.poll(() => f.observation.state?.service.connectionId).toBe(f.fixture.service.bridge.connectionId);
    await expect(prepared.run()).rejects.toThrow(/changed/);
    await expect(uncertain.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    await expect(uncertain.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(uncertain.status).toBe("unknown");
    expect(f.fixture.service.sent.filter((frame) => frame.method === "turn.start")).toHaveLength(2);
  });
});
