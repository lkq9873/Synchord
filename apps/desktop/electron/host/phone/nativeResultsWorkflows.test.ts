import { randomUUID } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import type { PhoneWorkflowSummary } from "../../../src/phoneContract";
import { PhoneConnection } from "../../../../../packages/phone-client/connection";
import { Gateway, RPC_ERRORS } from "../../../../../packages/phone-client/gateway";
import { pinnedFetch } from "../../../../../packages/phone-client/nativeAuthority";
import { loopbackTransport } from "./testNativeClient";
import { gatewayFixture, ORIGIN } from "./testOperations";

const closers: Array<() => void | Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0).reverse()) await close(); });
const run: PhoneWorkflowSummary = { id: "run", name: "Review", status: "running", updatedAtUnixMs: 1,
  currentStepIndex: 0, steps: [{ id: "step", role: "review", sessionId: "session", status: "running", turnId: "turn" }], canStop: true };

/** Real owned HTTP/WebSocket gateway; the desktop renderer and Agent are fixtures. */
async function client() {
  const f = await gatewayFixture(); closers.push(f.close);
  const transport = loopbackTransport(f.port);
  const requests: Array<{ method: string; id: string; params: Record<string, unknown> }> = [];
  let lost: string | undefined, before: ((method: string) => Promise<void>) | undefined, sockets = 0;
  const gateway = new Gateway(f.token, pinnedFetch(ORIGIN, async (url, init) => {
    const frame = String(url).endsWith("/rpc") ? JSON.parse(String(init?.body)) : undefined;
    if (frame) { requests.push(frame); await before?.(frame.method); }
    const response = await transport(url, init);
    if (lost && frame?.method === lost) { lost = undefined; throw new TypeError("Reply lost after acceptance"); }
    return response;
  }), randomUUID);
  const connection = new PhoneConnection(gateway, { origin: ORIGIN, serverId: f.serverId, deviceId: f.device.id, requestId: randomUUID,
    makeSocket: (url, protocols) => {
      sockets++;
      return new WebSocket(`ws://127.0.0.1:${f.port}${new URL(url).pathname}`, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]);
    } });
  closers.push(() => connection.dispose()); connection.setForeground(true);
  await expect.poll(() => connection.open).toBe(true);
  await expect.poll(() => connection.snapshot().state?.catalog?.sessions.length).toBe(1);
  const publish = async (runs = [run]) => {
    const { workflowRevision } = f.gateway.publishWorkflows({ runs }) as { workflowRevision: number };
    await expect.poll(() => connection.snapshot().state?.workflows.revision).toBe(workflowRevision);
    return workflowRevision;
  };
  return { ...f, connection, requests, publish, sockets: () => sockets, lose(method: string) { lost = method; },
    before(value: typeof before) { before = value; } };
}

describe("native result reads and workflow stops through the gateway", () => {
  it("reads archived tool pages, images and retained tasks without reopening an Agent", async () => {
    const f = await client(), imageId = randomUUID();
    f.service.sessions[0].archived = true; f.service.sessions[0].live = false;
    const dataBase64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aEVEAAAAASUVORK5CYII=";
    const image = { imageId, mimeType: "image/png", dataBase64, byteLen: Buffer.from(dataBase64, "base64").length };
    f.service.override((method, params) => {
      if (method === "session.readToolOutput") {
        expect(params).toEqual({ sessionId: "session", toolCallId: "tool", offset: params.offset });
        if (params.offset === 0) return { text: "你好", nextOffset: 6, end: false };
        expect(params.offset).toBe(6); return { text: "!", nextOffset: 7, end: true };
      }
      if (method === "session.readToolImage") { expect(params).toEqual({ sessionId: "session", imageId }); return image; }
      if (method === "task.read") {
        expect(params.sessionId).toBe("session");
        return params.taskId === "child" ? { output: { text: "retained", omittedBytes: 23 } } : {};
      }
    });
    const results = f.connection.results("session"), first = await results.toolOutput("tool");
    await expect(results.toolOutput("tool", first.nextOffset)).resolves.toEqual({ text: "!", nextOffset: 7, end: true });
    await expect(results.toolImage(imageId)).resolves.toEqual(image);
    await expect(results.task("child")).resolves.toEqual({ output: { text: "retained", omittedBytes: 23 } });
    await expect(results.task("no-output")).resolves.toEqual({});
    expect(f.service.sent.some((frame) => ["session.open", "session.create", "turn.start"].includes(frame.method))).toBe(false);
    expect(f.requests.filter((frame) => frame.method === "session.readToolOutput").map((frame) => frame.params.offset)).toEqual([0, 6]);
  });

  it("discards an old foreground read and refuses further requests through its handle", async () => {
    const f = await client(); let complete!: (value: unknown) => void;
    f.service.override((method) => method === "task.read" ? new Promise((resolve) => { complete = resolve; }) : undefined);
    const old = f.connection.results("session"), reading = old.task("child"), stale = expect(reading).rejects.toThrow(/connection changed/);
    await expect.poll(() => !!complete).toBe(true);
    f.connection.setForeground(false); f.connection.setForeground(true);
    await expect.poll(() => f.connection.open).toBe(true);
    f.service.override((method) => method === "task.read" ? { output: { text: "fresh" } } : undefined);
    await expect(f.connection.results("session").task("child")).resolves.toEqual({ output: { text: "fresh" } });
    complete({ output: { text: "old" } }); await stale;
    const count = f.requests.length;
    await expect(old.task("child")).rejects.toThrow(/connection changed/);
    expect(f.requests).toHaveLength(count);
  });

  it("does not carry a paginated result handle across a service change inside one socket", async () => {
    const f = await client();
    f.service.override((method) => method === "session.readToolOutput" ? { text: "part", nextOffset: 4, end: false } : undefined);
    const old = f.connection.results("session"), first = await old.toolOutput("tool");
    await f.service.bridge.disconnect(); await expect.poll(() => f.connection.open).toBe(false);
    await f.service.bridge.connect(undefined, "fixture-only"); await expect.poll(() => f.connection.open).toBe(true);
    await expect(old.toolOutput("tool", first.nextOffset)).rejects.toThrow(/connection changed/);
    expect(f.requests.filter((frame) => frame.method === "session.readToolOutput")).toHaveLength(1);
    await expect(f.connection.results("session").toolOutput("tool")).resolves.toEqual(first);
    expect(f.sockets()).toBe(1);
  });

  it("stops once and recovers a lost acknowledgement after the workflow disappears", async () => {
    const f = await client(), revision = await f.publish(); f.lose("workflow.stop");
    const command = f.connection.actions.prepareWorkflowStop("run", revision), first = command.run();
    expect(command.run()).toBe(first);
    const lost = expect(first).rejects.toThrow(/Reply lost/);
    await expect.poll(() => f.workflowStops.length).toBe(1);
    expect(f.workflowStops[0]).toMatchObject({ runId: "run", workflowRevision: revision });
    await f.publish([]);
    expect(f.gateway.completeWorkflowStop({ requestId: f.workflowStops[0].requestId, accepted: true })).toEqual({ recorded: true });
    await lost;
    f.connection.setForeground(false); f.connection.setForeground(true); await expect.poll(() => f.connection.open).toBe(true);
    await expect(command.run()).resolves.toEqual({ accepted: true });
    const stops = f.requests.filter((frame) => frame.method === "workflow.stop");
    expect(stops).toHaveLength(2); expect(stops[1]).toEqual(stops[0]); expect(f.workflowStops).toHaveLength(1);
  });

  it("lets the gateway refuse a workflow revision that changed after client admission", async () => {
    const f = await client(), revision = await f.publish(); let forward!: () => void, entered!: () => void;
    const arrived = new Promise<void>((resolve) => { entered = resolve; }), held = new Promise<void>((resolve) => { forward = resolve; });
    f.before(async (method) => { if (method === "workflow.stop") { entered(); await held; } });
    const command = f.connection.actions.prepareWorkflowStop("run", revision), failed = expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.workflowUnavailable });
    await arrived; await f.publish(); forward(); await failed;
    expect(command.status).toBe("refused"); expect(f.workflowStops).toHaveLength(0);
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.workflowUnavailable });
    expect(f.requests.filter((frame) => frame.method === "workflow.stop")).toHaveLength(1);
  });

  it.each(["lost", "rejected"])("keeps renderer %s as an unknown stop outcome without replay", async (mode) => {
    const f = await client(), revision = await f.publish(), command = f.connection.actions.prepareWorkflowStop("run", revision);
    const failed = expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    await expect.poll(() => f.workflowStops.length).toBe(1);
    if (mode === "lost") f.gateway.rendererLost();
    else f.gateway.completeWorkflowStop({ requestId: f.workflowStops[0].requestId, accepted: false, error: "Fixture renderer failure" });
    await failed; expect(command.status).toBe("unknown");
    await expect(command.run()).rejects.toMatchObject({ code: RPC_ERRORS.outcomeUnknown });
    expect(f.workflowStops).toHaveLength(1); expect(f.requests.filter((frame) => frame.method === "workflow.stop")).toHaveLength(1);
  });
});
