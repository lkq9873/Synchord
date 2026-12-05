import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { deflateSync } from "node:zlib";

import { afterAll, beforeAll, describe, expect, it } from "vitest";

import type { SessionEvent } from "../../../src/generated/SessionEvent";
import { CommandId, Gateway, PhoneRpcError, RPC_ERRORS, pairDevice } from "../../../src/phone/gateway";
import { PhoneSocket, type SocketStatus } from "../../../src/phone/socket";
import type { PhoneAgent, PhoneCatalog, PhonePending, PhoneSessionView } from "../../../src/phoneContract";
import { AgentdBridge } from "../agentdBridge";
import { spawnAgentdService } from "../serviceProcess";
import { PhoneGateway } from "./gateway";
import { ORIGIN } from "./testOperations";

/**
 * The phone page's client through this gateway to a real `agentd` and a real
 * Agent: a conversation started from the phone, words and a picture sent,
 * and a setting changed, with no stand-in anywhere between.
 *
 * Everything else here answers the gateway from a fixture service, which is
 * where its rules belong. This exists because what the phone asks for is only
 * worth having if the Agent the user signed in to actually does it.
 *
 * It spends the user's own allowance, so it never runs unless asked to, and
 * should be asked for the cheapest model at the lowest effort:
 *
 *   SYNCHORD_LIVE_PHONE_AGENT     codex, claude, antigravity, grok or muse
 *   SYNCHORD_LIVE_PHONE_MODEL     that Agent's cheapest model (else its default)
 *   SYNCHORD_LIVE_PHONE_EFFORT    its lowest effort, where it takes one
 *   SYNCHORD_LIVE_PHONE_ASK_MODE  one of its approval modes that asks before it
 *                                 writes, for the approval answered from the phone
 *   SYNCHORD_LIVE_PHONE_ONLY      `basics` or `approval`, to spend on one check
 *   SYNCHORD_LIVE_AGENTD          on Windows, the service's path in WSL
 *
 * The service gets a state directory of its own and the other four Agents
 * are named as not installed, so nothing of the user's Synchord is read or
 * written and only the chosen Agent's CLI starts. The conversation it leaves
 * in that Agent's own history is in a throwaway folder.
 */
const WINDOWS = process.platform === "win32";
const AGENT = process.env.SYNCHORD_LIVE_PHONE_AGENT;
const SERVICE = WINDOWS ? process.env.SYNCHORD_LIVE_AGENTD : resolve(import.meta.dirname, "../../../../../target/release/agentd");
const VENDOR_PATHS: Record<string, string> = {
  grok: "SYNCHORD_GROK_PATH", muse: "SYNCHORD_MUSE_PATH", codex: "SYNCHORD_CODEX_PATH",
  claude: "SYNCHORD_CLAUDE_PATH", antigravity: "SYNCHORD_ANTIGRAVITY_SERVER_PATH",
};

/** Run a program on the Agent machine, whichever machine that is. */
function onAgentMachine(program: string, args: string[]): void {
  if (WINDOWS) execFileSync("wsl.exe", ["--exec", program, ...args], { windowsHide: true });
  else execFileSync(program, args);
}

const CRC = Array.from({ length: 256 }, (_, index) => {
  let value = index;
  for (let bit = 0; bit < 8; bit += 1) value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
  return value >>> 0;
});
function crc32(bytes: Buffer): number {
  let value = 0xffffffff;
  for (const byte of bytes) value = CRC[(value ^ byte) & 0xff] ^ (value >>> 8);
  return (value ^ 0xffffffff) >>> 0;
}

/** A picture of one colour, as a phone's photo would arrive: a PNG, base64. */
function picture(size: number, [red, green, blue]: [number, number, number]): string {
  const row = Buffer.alloc(1 + size * 3);
  for (let x = 0; x < size; x += 1) row.set([red, green, blue], 1 + x * 3);
  const chunk = (type: string, data: Buffer) => {
    const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const framed = Buffer.alloc(8 + data.length + 4);
    framed.writeUInt32BE(data.length, 0);
    body.copy(framed, 4);
    framed.writeUInt32BE(crc32(body), 8 + data.length);
    return framed;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header.set([8, 2, 0, 0, 0], 8); // eight bits a channel, RGB
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", header),
    chunk("IDAT", deflateSync(Buffer.concat(Array.from({ length: size }, () => row)))), chunk("IEND", Buffer.alloc(0)),
  ]).toString("base64");
}

/** The page's `fetch`: a browser names the page's origin on anything but a read. */
function pageFetch(port: number): typeof fetch {
  return (input, init) => fetch(`http://127.0.0.1:${port}${String(input)}`, {
    ...init, headers: { ...(init?.headers as Record<string, string> | undefined), ...((init?.method ?? "GET") === "GET" ? {} : { Origin: ORIGIN }) },
  });
}

describe.skipIf(!AGENT || !SERVICE)(`the phone's client through the gateway to a real ${AGENT ?? "Agent"}`, () => {
  const scratch = `/tmp/synchord-phone-live-${process.pid}-${Date.now()}`;
  const workspace = `${scratch}/workspace`;
  const previous = new Map<string, string | undefined>();
  const set = (name: string, value: string) => { previous.set(name, process.env[name]); process.env[name] = value; };

  beforeAll(() => {
    expect(Object.keys(VENDOR_PATHS), "SYNCHORD_LIVE_PHONE_AGENT").toContain(AGENT);
    onAgentMachine("/bin/mkdir", ["-p", `${scratch}/state`, workspace]);
    const forwarded = ["SYNCHORD_STATE_DIR"];
    set("SYNCHORD_STATE_DIR", `${scratch}/state`);
    for (const [agent, variable] of Object.entries(VENDOR_PATHS)) {
      if (agent === AGENT) continue;
      set(variable, `${scratch}/not-installed`);
      forwarded.push(variable);
    }
    // These are Linux paths already: they cross into WSL as they are.
    const kept = (process.env.WSLENV ?? "").split(":").filter((entry) => entry && !forwarded.includes(entry.split("/")[0]));
    set("WSLENV", [...kept, ...forwarded].join(":"));
  });

  afterAll(() => {
    for (const [name, value] of previous) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
    try { onAgentMachine("/bin/rm", ["-rf", scratch]); } catch { /* a throwaway folder under /tmp */ }
  });

  /** A paired phone's client, its socket open, on a gateway over a real service. */
  async function live() {
    const root = mkdtempSync(join(tmpdir(), "synchord-phone-live-"));
    const bridge = new AgentdBridge(spawnAgentdService);
    const stderr: string[] = [];
    bridge.attach({ request: () => true, notification: () => undefined, exit: () => undefined, stderr: (line: string) => void stderr.push(line) });
    await bridge.connect(undefined, SERVICE!);
    // A folder the desktop has opened: the phone starts conversations nowhere else.
    await bridge.call("project.add", { workspacePath: workspace });

    const listener = createServer();
    await new Promise<void>((settle) => listener.listen(0, "127.0.0.1", settle));
    const port = (listener.address() as { port: number }).port;
    await new Promise<void>((settle) => listener.close(() => settle()));
    const gateway = new PhoneGateway({
      directory: join(root, "phone"), staticRoot: join(root, "dist", "phone"), bridge,
      service: () => ({ connected: bridge.connectionId !== null, connectionId: bridge.connectionId }),
    });
    await gateway.configure({ enabled: true, port, publicOrigin: ORIGIN });
    const request = pageFetch(port);
    const paired = await pairDevice((await gateway.createPairingCode()).code, "Live phone", request);
    const phone = new Gateway(paired.token, request);

    const statuses: SocketStatus[] = [];
    const events: SessionEvent[] = [];
    const asked: PhonePending[] = [];
    // Whatever asks is refused unless a check says what to answer.
    const answers: { approval(pending: Extract<PhonePending, { kind: "approval" }>): Record<string, unknown> } = { approval: () => ({}) };
    const socket = new PhoneSocket(phone, {
      status: (status) => statuses.push(status),
      state: () => undefined,
      event: (event) => events.push(event),
      request: (pending) => {
        asked.push(pending);
        void phone.rpc(pending.kind === "approval" ? "approval.respond" : "input.respond",
          { requestId: pending.requestId, response: pending.kind === "approval" ? answers.approval(pending) : { action: "decline", values: {} } }).catch(() => undefined);
      },
      dismiss: () => undefined,
    }, (url, protocols) => new WebSocket(url, { protocols, headers: { Origin: ORIGIN } } as unknown as string[]), `http://127.0.0.1:${port}`);
    socket.start();
    await expect.poll(() => statuses.at(-1), { timeout: 30_000 }).toBe("open");

    // What the new-conversation sheet reads.
    const { agents } = await phone.rpc<{ agents: PhoneAgent[] }>("agent.list", {});
    const agent = agents.find((candidate) => candidate.id === AGENT);
    expect(agent?.available, `${AGENT} as this computer has it: ${JSON.stringify(agent)}`).toBe(true);
    expect(agents.filter((candidate) => candidate.available).map((candidate) => candidate.id)).toEqual([AGENT]);
    const catalog = await phone.rpc<PhoneCatalog>("session.list", {});
    expect(catalog.projects.map((project) => project.workspacePath)).toContain(workspace);
    const model = process.env.SYNCHORD_LIVE_PHONE_MODEL || undefined, effort = process.env.SYNCHORD_LIVE_PHONE_EFFORT || undefined;
    const made: string[] = [];

    /** A conversation started from the phone, as its sheet starts one. */
    const start = async (choices: Record<string, unknown> = {}) => {
      const { sessionId } = await new CommandId().run<{ sessionId: string }>(phone, "session.create", {
        workspacePath: workspace, agent: agent!.id, ...(model ? { model } : {}), ...(effort ? { reasoningEffort: effort } : {}), ...choices,
      });
      made.push(sessionId);
      await socket.watch([sessionId]);
      return sessionId;
    };
    /** One turn from the phone, to its end: how it ended and what the Agent said. */
    const turn = async (sessionId: string, params: Record<string, unknown>) => {
      const sending = new CommandId();
      let turnId = "";
      // The Agent may still be coming up: the page waits a moment and asks again.
      for (let attempt = 0; !turnId; attempt += 1) {
        try {
          ({ turnId } = await sending.run<{ turnId: string }>(phone, "turn.start", { sessionId, ...params }));
        } catch (cause) {
          if (!(cause instanceof PhoneRpcError && cause.code === RPC_ERRORS.capabilityUnavailable) || attempt >= 5) throw cause;
          await new Promise((settle) => setTimeout(settle, 800));
        }
      }
      const ended = () => events.find((event) => event.turnId === turnId && event.event.type === "turn_completed");
      await expect.poll(() => Boolean(ended()), { timeout: 240_000, interval: 500 }).toBe(true);
      const end = ended()!.event as Extract<SessionEvent["event"], { type: "turn_completed" }>;
      const text = events.filter((event) => event.turnId === turnId && event.event.type === "agent_message_chunk")
        .map((event) => (event.event as { text: string }).text).join("");
      return { status: end.status, reason: end.stop_reason, text };
    };
    const told: Record<string, unknown> = {
      agent: AGENT, model: model ?? "(the Agent's default)", effort: effort ?? "(the Agent's default)",
      offered: { models: agent!.models, efforts: agent!.reasoningEfforts, modes: agent!.permissionModes.map((mode) => mode.value) },
    };
    const close = async () => {
      told.asked = asked.map((pending) => `${pending.kind}: ${pending.request.title}`);
      console.log(`phone live check: ${JSON.stringify(told, null, 2)}`);
      if (stderr.length) console.log(`service said: ${stderr.slice(-12).join(" | ").slice(0, 2000)}`);
      socket.stop();
      await gateway.stop().catch(() => undefined);
      for (const sessionId of made) await bridge.call("session.delete", { sessionId }).catch(() => undefined);
      await bridge.disconnect().catch(() => undefined);
      rmSync(root, { recursive: true, force: true });
    };
    return { phone, agent: agent!, asked, answers, start, turn, told, close };
  }

  const ONLY = process.env.SYNCHORD_LIVE_PHONE_ONLY;
  it.skipIf(ONLY === "approval")("starts a conversation, sends words and a picture, and changes a setting", async () => {
    const { phone, start, turn, told, close } = await live();
    try {
      const sessionId = await start();
      const words = await turn(sessionId, { prompt: "Without using any tool, reply with the single word pong and nothing else." });
      told.words = words;
      expect(words.status, JSON.stringify(words)).toBe("completed");
      expect(words.text).toMatch(/pong/i);

      const view = await phone.rpc<PhoneSessionView>("session.inspect", { sessionId });
      told.takesImages = view.snapshot.acceptsImagePrompts;
      if (view.snapshot.acceptsImagePrompts) {
        const seen = await turn(sessionId, {
          prompt: "Without using any tool: what single colour fills this picture? Answer with one English word.",
          attachments: [{ type: "image", name: "colour.png", media_type: "image/png", data_base64: picture(64, [220, 20, 20]) }],
        });
        told.picture = seen;
        expect(seen.status, JSON.stringify(seen)).toBe("completed");
        expect(seen.text).toMatch(/red/i);
      }

      // The chip over the message box: a model or an effort that changes in place.
      const settings = (await phone.rpc<PhoneSessionView>("session.inspect", { sessionId })).snapshot.configOptions;
      told.settings = settings.map((option) => ({ id: option.id, now: option.currentValue, change: option.changeBehavior, choices: option.choices.length }));
      const changeable = settings.find((option) => option.id === "reasoning_effort" && option.changeBehavior === "live" && option.choices.length > 1)
        ?? settings.find((option) => option.id === "model" && option.changeBehavior === "live" && option.choices.length > 1);
      if (changeable) {
        const next = changeable.choices.find((choice) => choice.value !== changeable.currentValue)!.value;
        const changed = await new CommandId().run(phone, "session.configure", { sessionId, configId: changeable.id, value: next });
        expect(changed).toEqual({ configId: changeable.id, value: next });
        const after = (await phone.rpc<PhoneSessionView>("session.inspect", { sessionId })).snapshot.configOptions.find((option) => option.id === changeable.id);
        told.changed = { id: changeable.id, from: changeable.currentValue, to: after?.currentValue };
        expect(after?.currentValue).toBe(next);
      }

      // The desktop's list has the conversation the phone started, in its project.
      const listed = await phone.rpc<PhoneCatalog>("session.list", {});
      expect(listed.sessions.map((session) => session.sessionId)).toContain(sessionId);
    } finally {
      await close();
    }
  }, 900_000);

  const ASK_MODE = process.env.SYNCHORD_LIVE_PHONE_ASK_MODE;
  it.skipIf(!ASK_MODE || ONLY === "basics")("answers the Agent's approval from the phone, and the Agent goes on with it", async () => {
    const { phone, agent, asked, answers, start, turn, told, close } = await live();
    try {
      expect(agent.permissionModes.map((mode) => mode.value), "SYNCHORD_LIVE_PHONE_ASK_MODE").toContain(ASK_MODE);
      expect(agent.dangerousPermissionModes).not.toContain(ASK_MODE);
      // Allowed once, by the option the Agent offers for that: never one that lasts.
      const offeredOnce: string[] = [];
      answers.approval = (pending) => {
        const options = pending.request.options;
        const once = options.find((option) => /allow|approve|accept|yes|proceed/i.test(`${option.optionId} ${option.label}`) && !/always|session|conversation|project|remember/i.test(`${option.optionId} ${option.label}`)) ?? options[0];
        offeredOnce.push(`${options.map((option) => option.optionId).join("/")} -> ${once?.optionId}`);
        return once ? { optionId: once.optionId } : {};
      };
      const sessionId = await start({ permissionMode: ASK_MODE });
      // The mode the phone chose is the one the conversation runs in, where the Agent says which it is.
      const mode = (await phone.rpc<PhoneSessionView>("session.inspect", { sessionId })).snapshot.configOptions
        .find((option) => ["permission_mode", "mode"].includes(option.id));
      told.modeNow = mode ? { id: mode.id, now: mode.currentValue } : "(not reported)";
      if (mode) expect(mode.currentValue).toBe(ASK_MODE);
      const wrote = await turn(sessionId, { prompt: "Create a file named phone-live.txt in the current folder whose whole content is the word ok. Then reply with the single word done." });
      Object.assign(told, { mode: ASK_MODE, wrote, approvals: offeredOnce });
      expect(asked.filter((pending) => pending.kind === "approval").length, "the Agent asked before writing").toBeGreaterThan(0);
      expect(wrote.status, JSON.stringify(wrote)).toBe("completed");
      const written = WINDOWS
        ? execFileSync("wsl.exe", ["--exec", "/bin/cat", `${workspace}/phone-live.txt`], { encoding: "utf8", windowsHide: true })
        : execFileSync("/bin/cat", [`${workspace}/phone-live.txt`], { encoding: "utf8" });
      expect(written.trim()).toBe("ok");
    } finally {
      await close();
    }
  }, 900_000);
});
