import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer, request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { AgentdBridge, type HostRequests } from "../agentdBridge";
import type { PhonePairResponse } from "../../../src/phoneContract";
import type { SessionOverview } from "../../../src/generated/SessionOverview";
import { PhoneGateway, type PhoneGatewayOptions } from "./gateway";

export const ORIGIN = "https://phone-operations.example.ts.net";
export const approval = { sessionId: "session", turnId: "turn", approvalId: "approval", title: "Allow command",
  options: [{ optionId: "allow", label: "Allow" }, { optionId: "feedback", label: "Change plan" }], detail: { feedbackOption: "feedback" } };
export const input = { sessionId: "session", inputId: "question", title: "Trust folder", fields: [], clarifies: true };
export async function serviceFixture(host?: HostRequests) {
  const pipes: Array<{ stdin: PassThrough; stdout: PassThrough; stderr: PassThrough }> = [];
  let output: PassThrough;
  const sent: any[] = [], notifications: any[] = [], requests: any[] = [];
  const sessions: SessionOverview[] = [{ sessionId: "session", workspaceRoot: "project", workspacePath: "/agent/worktree",
    agent: "codex", agentVersion: "fixture", transport: "native", title: "Fixture", favorite: false, archived: false,
    createdAtUnixMs: 0, updatedAtUnixMs: 1, runtime: "ready", live: true, seq: 0, acceptsTurnSteering: true, tasks: null }];
  const snapshot = () => ({ ...sessions[0], configOptions: [], commands: [], turns: [] });
  let override: ((method: string, params: any) => unknown | Promise<unknown>) | undefined;
  let accept = true;
  const emit = (message: unknown) => output.write(`${JSON.stringify(message)}\n`);
  const spawn = () => {
    const stdin = new PassThrough(), stdout = new PassThrough(), stderr = new PassThrough();
    output = stdout; pipes.push({ stdin, stdout, stderr });
    // A delayed reply stays on its original connection, including after exit.
    const write = (message: unknown) => stdout.write(`${JSON.stringify(message)}\n`);
    let buffered = "";
    stdin.on("data", (chunk) => {
      buffered += chunk.toString(); const lines = buffered.split("\n"); buffered = lines.pop()!;
      for (const line of lines.filter(Boolean)) {
        const frame = JSON.parse(line); sent.push(frame);
        if (!frame.method) continue;
        const respond = (result: unknown) => write({ jsonrpc: "2.0", id: frame.id, result });
        void Promise.resolve().then(async () => {
          const custom = override?.(frame.method, frame.params);
          if (custom !== undefined) { respond(await custom); return; }
          if (frame.method === "session.list") respond({ projects: [], sessions });
          else if (frame.method === "session.inspect") {
            if (frame.params.sessionId !== "session") write({ jsonrpc: "2.0", id: frame.id, error: { code: -32004, message: "private vendor error" } });
            else respond({ session: sessions[0], snapshot: snapshot() });
          } else if (frame.method === "session.open") { sessions[0].live = true; respond({ snapshot: snapshot() }); }
          else if (frame.method === "turn.start") { sessions[0].runtime = "running"; sessions[0].activeTurnId = "turn"; respond({ turnId: "turn" }); }
          else if (frame.method === "turn.cancel") { sessions[0].runtime = "ready"; delete sessions[0].activeTurnId; respond({ cancelled: true }); }
          else if (frame.method === "turn.steer" || frame.method === "task.stop" || frame.method === "task.message") respond({ accepted: true });
          else respond({});
        }).catch(() => undefined);
      }
    });
    return { stdin, stdout, stderr, pid: undefined, kill() {}, onExit() {}, onError() {} };
  };
  const bridge = new AgentdBridge(spawn, host);
  bridge.attach({ request: (entry) => { requests.push(entry); return accept; }, notification: (entry) => notifications.push(entry), exit() {}, stderr() {} });
  bridge.enableDecisionBroker(); await bridge.connect(undefined, "fixture-only");
  return { bridge, emit, sent, sessions, snapshot, requests, notifications,
    override(value: typeof override) { override = value; }, accept(value: boolean) { accept = value; },
    async close() { await bridge.disconnect(); for (const pipe of pipes) { pipe.stdin.destroy(); pipe.stdout.destroy(); pipe.stderr.destroy(); } } };
}
export async function gatewayFixture(options: Partial<PhoneGatewayOptions> = {}) {
  const service = await serviceFixture(), root = mkdtempSync(join(tmpdir(), "synchord-phone-operations-"));
  const listener = createServer(); await new Promise<void>((resolve) => listener.listen(0, "127.0.0.1", resolve));
  const port = (listener.address() as { port: number }).port; await new Promise<void>((resolve) => listener.close(() => resolve()));
  const workflowStops: any[] = [];
  const gateway = new PhoneGateway({ directory: join(root, "phone"), staticRoot: join(root, "dist", "phone"), bridge: service.bridge,
    service: () => ({ connected: service.bridge.connectionId !== null, connectionId: service.bridge.connectionId }),
    workflowStop: (entry) => { workflowStops.push(entry); return true; }, ...options });
  await gateway.configure({ enabled: true, port, publicOrigin: ORIGIN });
  const { code } = await gateway.createPairingCode();
  const paired = (await http({ port }, "pair", { code, name: "Fixture phone" })).json as PhonePairResponse;
  return { service, root, port, gateway, workflowStops, ...paired,
    async close() { await gateway.stop(); await service.close(); rmSync(root, { recursive: true, force: true }); } };
}
export function http(f: { port: number; token?: string }, path: string, body?: unknown): Promise<{ status: number; json: any }> {
  return new Promise((resolve, reject) => {
    const req = request({ host: "127.0.0.1", port: f.port, path: `/phone/api/v1/${path}`, method: body === undefined ? "GET" : "POST", agent: false,
      headers: { Host: `127.0.0.1:${f.port}`, Origin: ORIGIN, "Content-Type": "application/json", ...(f.token ? { Authorization: `Bearer ${f.token}` } : {}) } }, (res) => {
      const chunks: Buffer[] = []; res.on("data", (chunk) => chunks.push(chunk)); res.on("error", reject);
      res.on("end", () => resolve({ status: res.statusCode!, json: JSON.parse(Buffer.concat(chunks).toString()) }));
    }); req.on("error", reject); req.end(body === undefined ? undefined : JSON.stringify(body));
  });
}
export const rpc = (f: { port: number; token: string }, method: string, params: unknown, id = randomUUID()) => http(f, "rpc", { jsonrpc: "2.0", id, method, params });
