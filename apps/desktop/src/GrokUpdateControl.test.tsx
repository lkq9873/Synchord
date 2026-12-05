// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { GrokUpdateControl } from "./GrokUpdateControl";
import { AgentInstallationRow } from "./AgentInstallationDetails";
import { LocaleProvider } from "./locale";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { GrokUpdateSnapshot } from "./generated/GrokUpdateSnapshot";
import { useGrokUpdate, type GrokUpdateControlState } from "./useGrokUpdate";
import type { callAgentd } from "./rpc";

afterEach(cleanup);

const available: GrokUpdateSnapshot = { phase: "available", checkId: "checked", currentVersion: "1.0.24", targetVersion: "1.0.25", automaticUpdates: false, installationAttempted: false };
const idle: GrokUpdateSnapshot = { phase: "idle", installationAttempted: false };

function control(snapshot = available): GrokUpdateControlState {
  return { snapshot, connected: true, pending: false, unavailable: false, refreshFailed: false, check: vi.fn(), apply: vi.fn(), status: vi.fn() };
}

it("names the exact version and native side effects before the user starts an update", () => {
  const update = control();
  render(<LocaleProvider locale="zh-Hans"><GrokUpdateControl update={update} /></LocaleProvider>);
  expect(screen.getByText(/关闭 Grok Build 自带的自动更新/)).toBeTruthy();
  expect(screen.getByText(/其他地方打开的 Grok Build 共享会话/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "更新至 1.0.25" }));
  expect(update.apply).toHaveBeenCalledOnce();
});

it("keeps an unknown outcome distinct from success and offers status recovery", () => {
  const update = { ...control({ ...available, phase: "installing" }), unavailable: true };
  render(<GrokUpdateControl update={update} />);
  expect(screen.queryByRole("button", { name: "Update to 1.0.25" })).toBeNull();
  expect((screen.getByRole("button", { name: "Check for updates" }) as HTMLButtonElement).disabled).toBe(true);
  expect(screen.getByRole("alert").textContent).toContain("outcome is unknown");
  fireEvent.click(screen.getByRole("button", { name: "Refresh update status" }));
  expect(update.status).toHaveBeenCalledOnce();
});

it("offers no installer for other Agents and disables update checks when disconnected", () => {
  const grokUpdate = { ...control(), connected: false };
  const agents = ["grok", "muse", "codex"].map((id) => ({ id, name: id, available: true, transports: [] })) as unknown as AgentDescriptor[];
  render(<>{agents.map((agent) => <AgentInstallationRow agent={agent} grokUpdate={grokUpdate} key={agent.id} />)}</>);
  const buttons = screen.getAllByRole("button", { name: "Check for updates", hidden: true });
  expect(buttons).toHaveLength(1);
  expect((buttons[0] as HTMLButtonElement).disabled).toBe(true);
});

it("polls a background operation and refreshes versions and Health once at completion", async () => {
  let statusCalls = 0;
  const mock = vi.fn(async (method: string) => {
    if (method === "grok.update.status") return statusCalls++ === 0 ? idle : { ...available, phase: "succeeded", currentVersion: "1.0.25", installationAttempted: true };
    if (method === "grok.update.check") return available;
    if (method === "grok.update.apply") return { ...available, phase: "installing", installationAttempted: true };
    return { agents: [] };
  });
  const refreshed = vi.fn();
  const { result } = renderHook(() => useGrokUpdate(true, refreshed, mock as typeof callAgentd));
  await waitFor(() => expect(result.current.pending).toBe(false));
  act(() => result.current.check());
  await waitFor(() => expect(result.current.snapshot?.phase).toBe("available"));
  act(() => { result.current.apply(); result.current.apply(); });
  await waitFor(() => expect(refreshed).toHaveBeenCalledOnce(), { timeout: 2500 });
  expect(mock.mock.calls.filter(([method]) => method === "grok.update.apply")).toHaveLength(1);
  expect(mock).toHaveBeenCalledWith("grok.update.apply", { checkId: "checked" });
  await waitFor(() => expect(result.current.snapshot?.phase).toBe("succeeded"));
  expect(refreshed).toHaveBeenCalledWith([], []);
});

it("also refreshes a failed native install without reporting it as success", async () => {
  const mock = vi.fn(async (method: string) => method === "grok.update.status"
    ? { ...available, phase: "failed", issue: "verification_failed", installationAttempted: true }
    : { agents: [] });
  const refreshed = vi.fn();
  const { result } = renderHook(() => useGrokUpdate(true, refreshed, mock as typeof callAgentd));
  await waitFor(() => expect(refreshed).toHaveBeenCalledOnce());
  expect(result.current.snapshot?.issue).toBe("verification_failed");
  expect(result.current.snapshot?.phase).toBe("failed");
});

it("ignores late replies from a previous connection", async () => {
  let finishOld: (snapshot: GrokUpdateSnapshot) => void = () => undefined;
  const old = new Promise<GrokUpdateSnapshot>((resolve) => { finishOld = resolve; });
  const mock = vi.fn().mockReturnValueOnce(old).mockResolvedValue(idle);
  const { result, rerender } = renderHook(({ connected }) => useGrokUpdate(connected, vi.fn(), mock as typeof callAgentd), { initialProps: { connected: true } });
  rerender({ connected: false });
  rerender({ connected: true });
  await waitFor(() => expect(result.current.snapshot?.phase).toBe("idle"));
  await act(async () => { finishOld(available); await old; });
  expect(result.current.snapshot?.phase).toBe("idle");
});

it("recovers status after a lost reply without automatically reinstalling", async () => {
  const mock = vi.fn().mockResolvedValueOnce(idle).mockRejectedValueOnce(new Error("lost reply")).mockResolvedValue(available);
  const { result } = renderHook(() => useGrokUpdate(true, vi.fn(), mock as typeof callAgentd));
  await waitFor(() => expect(result.current.pending).toBe(false));
  act(() => result.current.check());
  await waitFor(() => expect(result.current.unavailable).toBe(true));
  act(() => result.current.apply());
  expect(mock.mock.calls.filter(([method]) => method === "grok.update.apply")).toHaveLength(0);
  act(() => result.current.status());
  await waitFor(() => expect(result.current.unavailable).toBe(false));
  expect(result.current.snapshot?.phase).toBe("available");
});
