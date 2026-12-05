// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { AgentdNotificationEvent, AgentdServices } from "./desktopHostContract";
import { CodexSandboxRow } from "./CodexSandboxCard";
import { LocaleProvider } from "./locale";
import { agentdServices, callAgentd, listenAgentdNotifications } from "./rpc";

vi.mock("./rpc", () => ({ agentdServices: vi.fn(), callAgentd: vi.fn(), listenAgentdNotifications: vi.fn() }));
afterEach(cleanup);

const BUTTON = "Set up default sandbox (requires Administrator permissions)";
let status: string;
let heard: ((event: AgentdNotificationEvent) => void) | undefined;
const both: AgentdServices = { dual: true, services: [
  { side: "wsl", primary: true, state: "connected", serviceId: "wsl-1" },
  { side: "windows", primary: false, state: "connected", serviceId: "win-1" },
] };

beforeEach(() => {
  vi.resetAllMocks();
  status = "notConfigured";
  heard = undefined;
  vi.mocked(agentdServices).mockResolvedValue(both);
  vi.mocked(callAgentd).mockImplementation(async (method) => method === "agent.codexSandbox.readiness" ? { status } : { started: true });
  vi.mocked(listenAgentdNotifications).mockImplementation(async (listener) => { heard = listener; return () => { heard = undefined; }; });
});

const show = (locale: "en" | "zh-Hans" = "en", windowsService = true) => render(<LocaleProvider locale={locale}><ul><CodexSandboxRow windowsService={windowsService} /></ul></LocaleProvider>);

it("reads the Windows service's sandbox, starts its setup there, and reads it again once Codex says how it went", async () => {
  show();
  expect(await screen.findByText("Not set up yet.")).toBeTruthy();
  // The Windows service, the other of two.
  expect(callAgentd).toHaveBeenCalledWith("agent.codexSandbox.readiness", {}, "win-1");
  fireEvent.click(screen.getByRole("button", { name: BUTTON }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.codexSandbox.setupStart", {}, "win-1"));
  expect(await screen.findByText(/Windows asks you to allow it/)).toBeTruthy();
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Setting up…" }).disabled).toBe(true);
  status = "ready";
  await act(async () => { heard?.({ method: "agent.codexSandbox.setupCompleted", params: { outcome: "succeeded" } }); });
  expect(await screen.findByText("Set up: Codex's sandboxed modes run their commands in it.")).toBeTruthy();
  expect(screen.getByText("Set up.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: BUTTON })).toBeNull();
  expect(vi.mocked(callAgentd).mock.calls.filter(([method]) => method === "agent.codexSandbox.readiness")).toHaveLength(2);
});

it("says a setup that did not finish in the reader's language, Windows' own words with it", async () => {
  status = "updateRequired";
  show("zh-Hans");
  expect(await screen.findByText("需要重新配置。")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "设置默认沙箱（需要管理员权限）" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.codexSandbox.setupStart", {}, "win-1"));
  await act(async () => { heard?.({ method: "agent.codexSandbox.setupCompleted", params: { outcome: "failed", error: "The operation was canceled by the user. (os error 1223)" } }); });
  expect((await screen.findByRole("alert")).textContent).toBe("配置没有完成：操作被用户取消了（os error 1223）");
});

it("says a refused start, and asks the service in front where it is the Windows one", async () => {
  vi.mocked(agentdServices).mockResolvedValue({ dual: false, services: [{ side: "windows", primary: true, state: "connected", serviceId: "win-1" }] });
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "agent.codexSandbox.setupStart") throw new Error("remote RPC error -32000: Codex Windows sandbox setup is already running.");
    return { status };
  });
  show();
  expect(await screen.findByText("Not set up yet.")).toBeTruthy();
  expect(callAgentd).toHaveBeenCalledWith("agent.codexSandbox.readiness", {}, undefined);
  fireEvent.click(screen.getByRole("button", { name: BUTTON }));
  expect((await screen.findByRole("alert")).textContent).toBe("Codex Windows sandbox setup is already running.");
});

// The row stays where there is nothing to set up, greyed, and says why in place.
it("greys out without a Windows service, with it down, with Codex missing there, or on Linux, and says why", async () => {
  const why = (view: ReturnType<typeof show>) => view.container.querySelector(".agent-page-row-why")?.textContent;
  const wsl = show("en", false);
  expect(agentdServices).not.toHaveBeenCalled();
  expect(why(wsl)).toBe("Used only where the Agents run on Windows.");
  expect(wsl.container.querySelector(".agent-page-row")?.classList.contains("is-unavailable")).toBe(true);
  expect(screen.queryByRole("button", { name: BUTTON })).toBeNull();
  cleanup();
  vi.mocked(agentdServices).mockResolvedValue({ dual: true, services: [both.services[0], { ...both.services[1], state: "disconnected" }] });
  const down = show();
  await waitFor(() => expect(why(down)).toBe("The Windows service is not connected; connect it in Environment."));
  expect(callAgentd).not.toHaveBeenCalled();
  cleanup();
  vi.mocked(agentdServices).mockResolvedValue(both);
  vi.mocked(callAgentd).mockRejectedValue(new Error("remote RPC error -32000: Codex is unavailable on the Windows service."));
  const missing = show();
  await waitFor(() => expect(why(missing)).toBe("Codex is not installed on the Windows side."));
  cleanup();
  vi.mocked(callAgentd).mockResolvedValue({ status: "unsupported" });
  const linux = show();
  await waitFor(() => expect(callAgentd).toHaveBeenCalledTimes(2));
  await waitFor(() => expect(why(linux)).toBe("Used only where the Agents run on Windows."));
  expect(screen.queryByRole("button", { name: BUTTON })).toBeNull();
});
