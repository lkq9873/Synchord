import { describe, expect, it, vi } from "vitest";

import { parseConnectFailure } from "../../src/wslHost";
import { DESKTOP_CONTRACT_VERSION } from "../../src/desktopHostContract";
import { HOST_COMMAND_CHANNEL, HOST_EVENT_CHANNEL } from "./channels";
import { createBridge, type BridgeTransport } from "./bridgeFactory";
import { PHONE_LOCAL_COMMANDS } from "../../src/phoneContract";

function transport(answer: (payload: unknown) => unknown): BridgeTransport & {
  emit(event: string, payload: unknown): void;
  calls: unknown[];
} {
  let deliver: ((payload: unknown) => void) | undefined;
  const calls: unknown[] = [];
  return {
    calls,
    invoke: vi.fn(async (channel: string, payload: unknown) => {
      expect(channel).toBe(HOST_COMMAND_CHANNEL);
      calls.push(payload);
      return answer(payload);
    }),
    on(channel, listener) {
      expect(channel).toBe(HOST_EVENT_CHANNEL);
      deliver = listener;
    },
    emit(event, payload) {
      deliver?.({ event, payload });
    },
  };
}

describe("the bridge a window receives", () => {
  it("never sends phone administrative commands from a companion to IPC", async () => {
    const wire = transport(() => ({ ok: true, value: null }));
    const bridge = createBridge("companion", wire);
    for (const command of PHONE_LOCAL_COMMANDS) await expect(bridge.invoke(command, {})).rejects.toThrow(/not available/);
    expect(wire.calls).toEqual([]);
    const heard = vi.fn();
    bridge.on("phone-status", heard);
    wire.emit("phone-status", { devices: [{ name: "Private phone" }] });
    expect(heard).not.toHaveBeenCalled();
  });
  it("carries the surface the host assigned and the contract it speaks", () => {
    const bridge = createBridge("workbench", transport(() => ({ ok: true, value: null })));
    expect(bridge.host).toBe("electron");
    expect(bridge.surface).toBe("workbench");
    expect(bridge.contractVersion).toBe(DESKTOP_CONTRACT_VERSION);
  });

  it("forwards an allowed command with its payload", async () => {
    const wire = transport(() => ({ ok: true, value: { protocolVersion: 3 } }));
    const bridge = createBridge("workbench", wire);
    await expect(bridge.invoke("connectAgentd", { agentdPath: "agentd" })).resolves.toEqual({ protocolVersion: 3 });
    expect(wire.calls).toEqual([{ command: "connectAgentd", payload: { agentdPath: "agentd" } }]);
  });

  /**
   * The companion reads a status projection and asks to navigate. It was never
   * meant to see a prompt, a message chunk or a reverse approval, and it cannot
   * reach one by naming the command.
   */
  it("refuses a command the surface does not own, without touching IPC", async () => {
    const wire = transport(() => ({ ok: true, value: null }));
    const bridge = createBridge("companion", wire);
    await expect(bridge.invoke("callAgentd", { method: "turn.start", params: {} })).rejects.toThrow(
      /not available to the companion window/,
    );
    expect(wire.calls).toHaveLength(0);
  });

  it("refuses a command that is not in the contract at all", async () => {
    const bridge = createBridge("workbench", transport(() => ({ ok: true, value: null })));
    await expect(bridge.invoke("evalInMain", { code: "1" })).rejects.toThrow(/not available/);
  });

  /**
   * `ipcRenderer.invoke` decorates a rejection with its own prefix, so the host
   * answers with a result object instead. This is why: the workbench turns the
   * message back into a `ConnectFailure`, and only accepts text that is exactly
   * the encoded object.
   */
  it("rejects with the host's sentence, unwrapped, so the workbench can read it", async () => {
    const encoded = JSON.stringify({
      reason: "agentdMissing",
      message: "agentd was not found in this WSL distro.",
      detail: "exit 127",
    });
    const bridge = createBridge("workbench", transport(() => ({ ok: false, error: encoded })));
    const error = await bridge.invoke("connectAgentd", { agentdPath: "agentd" }).catch((cause: Error) => cause);
    expect(parseConnectFailure(error).reason).toBe("agentdMissing");
    expect(parseConnectFailure(error).detail).toBe("exit 127");
  });

  // Git refusing a WSL folder on Windows: the workbench names it by its data.
  it("keeps a service refusal's code and data on the error, its sentence unchanged", async () => {
    const said = "remote RPC error -32011: fatal: detected dubious ownership in repository at '//wsl.localhost/Ubuntu/home/person/site'";
    const bridge = createBridge("workbench", transport(() => ({ ok: false, error: said, code: -32011, data: { kind: "dubious_ownership" } })));
    const error = (await bridge.invoke("callAgentd", { method: "git.status", params: {} }).catch((cause: unknown) => cause)) as Error & { code?: number; data?: unknown };
    expect(error.message).toBe(said);
    expect(error.code).toBe(-32011);
    expect(error.data).toEqual({ kind: "dubious_ownership" });
  });

  it("treats a missing answer as a failure rather than a success", async () => {
    const bridge = createBridge("workbench", transport(() => undefined));
    await expect(bridge.invoke("getMachineStatus", undefined)).rejects.toThrow(/returned no answer/);
  });
});

describe("events a window may hear", () => {
  it("delivers an allowed event to every subscriber and stops on unsubscribe", () => {
    const wire = transport(() => ({ ok: true, value: null }));
    const bridge = createBridge("workbench", wire);
    const first = vi.fn();
    const second = vi.fn();
    const stop = bridge.on("agentd-notification", first);
    bridge.on("agentd-notification", second);

    wire.emit("agentd-notification", { method: "session.event" });
    expect(first).toHaveBeenCalledWith({ method: "session.event" });
    expect(second).toHaveBeenCalledOnce();

    stop();
    wire.emit("agentd-notification", { method: "again" });
    expect(first).toHaveBeenCalledOnce();
    expect(second).toHaveBeenCalledTimes(2);
  });

  it("does not deliver an event this surface does not own, even if the host sends it", () => {
    const wire = transport(() => ({ ok: true, value: null }));
    const bridge = createBridge("companion", wire);
    const heard = vi.fn();
    expect(bridge.on("agentd-request", heard)()).toBeUndefined();
    wire.emit("agentd-request", { id: 1, method: "approval.request" });
    expect(heard).not.toHaveBeenCalled();
  });

  it("keeps one throwing subscriber from silencing the others", () => {
    const wire = transport(() => ({ ok: true, value: null }));
    const bridge = createBridge("workbench", wire);
    const good = vi.fn();
    bridge.on("agentd-stderr", () => {
      throw new Error("subscriber failed");
    });
    bridge.on("agentd-stderr", good);
    wire.emit("agentd-stderr", "agentd ready on stdio");
    expect(good).toHaveBeenCalledWith("agentd ready on stdio");
  });
});
