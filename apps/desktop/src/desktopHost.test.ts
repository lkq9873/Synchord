// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";

import { DESKTOP_CONTRACT_VERSION, DesktopHostUnavailable, type DesktopHostBridge } from "./desktopHostContract";
import { desktopHostKind, invokeHost, invokeOptionalHost, listenHost, resetDesktopHost } from "./desktopHost";

function installBridge(bridge: Partial<DesktopHostBridge>): void {
  Object.assign(window, {
    synchord: { host: "electron", surface: "workbench", contractVersion: DESKTOP_CONTRACT_VERSION, invoke: vi.fn(), on: vi.fn(), ...bridge },
  });
  resetDesktopHost();
}

afterEach(() => {
  delete (window as { synchord?: unknown }).synchord;
  resetDesktopHost();
});

/**
 * One boundary, and a page that may have no host behind it at all -- `npm run
 * dev` in a browser tab, and every DOM test. The thing that must not happen is
 * a command quietly resolving to `undefined` where it cannot be performed: that
 * is how a workbench ends up showing a connected session that does not exist.
 */
describe("host detection", () => {
  it("uses the Electron bridge when the preload exposed one", async () => {
    const invoke = vi.fn().mockResolvedValue({ protocolVersion: 3 });
    installBridge({ invoke });
    expect(desktopHostKind()).toBe("electron");
    await expect(invokeHost("connectAgentd", { agentdPath: "agentd" })).resolves.toEqual({ protocolVersion: 3 });
    expect(invoke).toHaveBeenCalledWith("connectAgentd", { agentdPath: "agentd" });
  });

  it("reports no host in a plain browser page or a test", () => {
    resetDesktopHost();
    expect(desktopHostKind()).toBe("absent");
  });

  /**
   * A packaged preview launched against a stale `dist` would half-work: the
   * commands that still match would connect real sessions the rest of the
   * workbench cannot drive. Refusing is the smaller failure.
   */
  it("refuses a bridge that speaks a different contract", () => {
    installBridge({ contractVersion: 99 });
    expect(() => desktopHostKind()).toThrow(/Rebuild the preview/);
  });
});

describe("an action the host does not have", () => {
  it("refuses rather than resolving with nothing", async () => {
    resetDesktopHost();
    await expect(invokeHost("callAgentd", { method: "state.snapshot", params: {} })).rejects.toBeInstanceOf(
      DesktopHostUnavailable,
    );
  });

  it("says which host could not do it", async () => {
    resetDesktopHost();
    const error = await invokeHost("pickWorkspacePath", {}).catch((cause: Error) => cause);
    expect((error as Error).message).toContain("needs the Synchord desktop host");
  });

  it("falls back only where the workbench can genuinely carry on without it", async () => {
    resetDesktopHost();
    await expect(invokeOptionalHost("getMachineStatus", undefined, { connection: "disconnected", liveCount: 0, pendingApprovals: 0, sessions: [] })).resolves.toMatchObject({ connection: "disconnected" });
  });

  it("passes the host's error through unchanged, so a connect failure stays readable", async () => {
    const encoded = JSON.stringify({ reason: "wslMissing", message: "wsl.exe was not found." });
    installBridge({ invoke: vi.fn().mockRejectedValue(new Error(encoded)) });
    const error = await invokeHost("connectAgentd", { agentdPath: "agentd" }).catch((cause: Error) => cause);
    expect((error as Error).message).toBe(encoded);
  });
});

describe("events", () => {
  it("subscribes through the bridge and returns its unsubscribe", async () => {
    const stop = vi.fn();
    const on = vi.fn().mockReturnValue(stop);
    installBridge({ on });
    const heard = vi.fn();
    const unlisten = await listenHost("agentd-exit", heard);
    expect(on).toHaveBeenCalledWith("agentd-exit", expect.any(Function));
    on.mock.calls[0][1]({ code: 3 });
    expect(heard).toHaveBeenCalledWith({ code: 3 });
    unlisten();
    expect(stop).toHaveBeenCalledOnce();
  });

  it("is a silent no-op with no host, so a browser preview still renders", async () => {
    resetDesktopHost();
    const unlisten = await listenHost("agentd-notification", vi.fn());
    expect(unlisten).toBeTypeOf("function");
  });
});
