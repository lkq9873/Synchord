// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import type { WslHostStatus } from "./wslHost";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), probe: vi.fn(), install: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  installWsl: api.install,
  listenAgentd: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: api.probe,
}));
// A cold start waits out the last window's service a millisecond at a time here.
vi.mock("./wslHost", async (original) => ({ ...await original<typeof import("./wslHost")>(), PREVIOUS_SERVICE_WAIT_MS: 1 }));

const host = (over: Partial<WslHostStatus>): WslHostStatus => ({
  hostKind: "wsl", presence: "available", distros: [], selectedDistroFound: false, serviceSource: "bundled",
  agentd: { status: "unprobed" }, embedded: { available: true, version: "1.26.0", matchesInstalled: false }, ...over,
});
const distros = [{ name: "Ubuntu", state: "stopped" as const, version: 2, default: true }, { name: "Debian", state: "stopped" as const, version: 2, default: false }];

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  api.connect.mockResolvedValue({ protocolVersion: 1 });
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] }, projects: [], sessions: [] };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "agent.health") return { agents: [] };
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

// A new computer without WSL was told to install it
// and left there.
it("leads a computer without WSL to Windows' installer, and says what follows", async () => {
  api.probe.mockResolvedValue(host({ presence: "notInstalled" }));
  api.connect.mockRejectedValue(new Error(JSON.stringify({ reason: "wslNotInstalled", message: "Windows Subsystem for Linux is not installed or not enabled. Install WSL, then restart Synchord." })));
  api.install.mockResolvedValue({ started: true });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Install WSL" }));
  await waitFor(() => expect(api.install).toHaveBeenCalledWith("wsl"));
  expect(await screen.findByText(/The installer's window is open/)).toBeTruthy();
  // A first start with nothing to connect to did not try, and say it failed.
  expect(api.connect).not.toHaveBeenCalled();
});

it("says why the installer did not start", async () => {
  api.probe.mockResolvedValue(host({ presence: "noDistros" }));
  api.install.mockResolvedValue({ started: false, detail: "The operation was canceled by the user." });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Install Ubuntu" }));
  expect((await screen.findByRole("alert")).textContent).toBe("The installer did not start. Windows said: The operation was canceled by the user.");
  expect(api.install).toHaveBeenCalledWith("distribution");
});

// And: where several distributions are installed, which one is a choice.
it("asks a first start which distribution before it connects, and connects to the one chosen", async () => {
  api.probe.mockResolvedValue(host({ distros, defaultDistro: "Ubuntu", selectedDistro: "Ubuntu", selectedDistroFound: true }));
  render(<App />);
  fireEvent.click(await screen.findByRole("radio", { name: /Debian/ }));
  expect(api.connect).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Use Debian and connect" }));
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  expect(api.connect.mock.calls[0][0]).toMatchObject({ distro: "Debian" });
  // Kept: the next start is not asked.
  await waitFor(() => expect(JSON.parse(localStorage.getItem("synchord.desktop.settings.v11")!).distro).toBe("Debian"));
});

it("connects a desktop that has run before as it always has, several distributions or not", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  api.probe.mockResolvedValue(host({ distros, defaultDistro: "Ubuntu", selectedDistro: "Ubuntu", selectedDistroFound: true }));
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
  expect(screen.queryByRole("radio", { name: /Debian/ })).toBeNull();
});

it("connects a first start at once where there is nothing to ask", async () => {
  api.probe.mockResolvedValue(host({ distros: [distros[0]], defaultDistro: "Ubuntu", selectedDistro: "Ubuntu", selectedDistroFound: true }));
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(1));
});

// Reopened while the last window's service still closed its conversations: it
// holds the state's lock for up to 15 s after its window went.
it("connects once the last window's service has gone, rather than saying another service owns the state", async () => {
  localStorage.setItem("synchord.desktop.settings.v11", JSON.stringify(DEFAULT_DESKTOP_SETTINGS));
  api.probe.mockResolvedValue(host({ distros, defaultDistro: "Ubuntu", selectedDistro: "Ubuntu", selectedDistroFound: true }));
  const busy = new Error(JSON.stringify({
    reason: "protocolMismatch",
    message: "agentd stopped before it answered.",
    detail: "Error: another Synchord service is already using /home/person/.local/state/synchord; close the other Synchord window or service and try again",
  }));
  api.connect.mockRejectedValueOnce(busy).mockRejectedValueOnce(busy);
  render(<App />);
  await waitFor(() => expect(api.connect).toHaveBeenCalledTimes(3));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("state.snapshot", {}));
  expect(screen.queryByText(/already using/)).toBeNull();
});
