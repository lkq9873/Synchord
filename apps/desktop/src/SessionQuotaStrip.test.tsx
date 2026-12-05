// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentdNotificationEvent } from "./rpc";
import { callAgentd, listenAgentdNotifications } from "./rpc";
import { LocaleProvider } from "./locale";
import { SessionQuotaStrip } from "./SessionQuotaStrip";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), listenAgentdNotifications: vi.fn() }));
let notify: (event: AgentdNotificationEvent) => void;
const reading = { revision: 2, status: "ready", windows: [{ label: "Five hour", remainingPercent: 42, resetsAt: "2026-09-21T14:00:00Z" }], readAtMs: 1_790_000_000_000 };
beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(listenAgentdNotifications).mockImplementation(async (listener) => { notify = listener; return () => undefined; });
  vi.mocked(callAgentd).mockResolvedValue({ quota: reading });
});
afterEach(cleanup);
function publish(sessionId: string, quota: unknown) {
  act(() => { notify({ method: "session.quota", params: { sessionId, quota } }); });
}
describe("session quota", () => {
  it("keeps another session and stale cache responses from replacing the current reading", async () => {
    let resolve: (value: unknown) => void = () => {};
    vi.mocked(callAgentd).mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    render(<SessionQuotaStrip sessionId="one" connected />);
    await waitFor(() => expect(callAgentd).toHaveBeenCalled());
    publish("two", reading);
    expect(screen.queryByText("58% used")).toBeNull();
    publish("one", reading);
    await act(async () => { resolve({ quota: { ...reading, revision: 1, windows: [] } }); });
    expect(screen.getByText("58% used")).toBeTruthy();
    expect(screen.getByText(/Received/).textContent).not.toContain("Previous");
    expect(screen.getByText(/may use cached plan data/)).toBeTruthy();
  });
  it("retains failed readings as previous and refuses refresh after disconnect", async () => {
    const { rerender } = render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("58% used");
    publish("one", { ...reading, revision: 3, status: "error" });
    expect(screen.getByText("Could not refresh")).toBeTruthy();
    expect(screen.getAllByText(/Previous reading/)).toHaveLength(2);
    fireEvent.click(screen.getByText("Refresh allowance"));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.quota", { sessionId: "one", refresh: true }));
    publish("one", { ...reading, revision: 4, status: "closed" });
    expect(screen.getByText("No longer connected")).toBeTruthy();
    expect((screen.getByText("Refresh allowance") as HTMLButtonElement).disabled).toBe(true);
    rerender(<SessionQuotaStrip sessionId="one" connected={false} />);
    expect(screen.getByText("No longer connected")).toBeTruthy();
    expect(screen.getByText("58% used")).toBeTruthy();
    expect((screen.getByText("Refresh allowance") as HTMLButtonElement).disabled).toBe(true);
  });
  it("does not turn an unavailable measurement into unused allowance", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ quota: { revision: 1, status: "unavailable", windows: [] } });
    render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("Current allowance unavailable");
    expect(screen.queryByText(/% used/)).toBeNull();
    expect(screen.queryByText(/Received/)).toBeNull();
  });
});

describe("compact summary", () => {
  const summaryOf = (container: HTMLElement) => container.querySelector("summary")?.textContent ?? "";

  it("shows both windows' used percentages while collapsed", async () => {
    vi.mocked(callAgentd).mockResolvedValue({
      quota: {
        revision: 2, status: "ready",
        windows: [{ label: "Five hour", remainingPercent: 42 }, { label: "Seven day", remainingPercent: 87 }],
        readAtMs: 1_790_000_000_000,
      },
    });
    const { container } = render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("58% used");
    const summary = summaryOf(container);
    expect(summary).toContain("Plan allowance");
    expect(summary).toContain("5 hours 58%");
    expect(summary).toContain("7 days 13%");
    expect(summary).not.toContain("Previous");
    expect(screen.getByText("Reading available")).toBeTruthy();
    expect(screen.getByText(/Received/)).toBeTruthy();
    expect(screen.getByText(/may use cached plan data/)).toBeTruthy();
  });

  it("marks stale collapsed percentages as previous without hiding the failure", async () => {
    const { container } = render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("58% used");
    publish("one", { ...reading, revision: 3, status: "error" });
    const summary = summaryOf(container);
    expect(summary).toContain("5 hours 58%");
    expect(summary).toContain("Previous reading");
    expect(screen.getByText("Could not refresh")).toBeTruthy();
  });

  it("keeps previous collapsed percentages after disconnect with refresh disabled", async () => {
    const { container, rerender } = render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("58% used");
    rerender(<SessionQuotaStrip sessionId="one" connected={false} />);
    const summary = summaryOf(container);
    expect(summary).toContain("5 hours 58%");
    expect(summary).toContain("Previous reading");
    expect(screen.getByText("No longer connected")).toBeTruthy();
  });

  it("shows zero and unknown collapsed readings without confusing them", async () => {
    vi.mocked(callAgentd).mockResolvedValue({
      quota: {
        revision: 2, status: "ready",
        windows: [{ label: "Five hour", remainingPercent: 0 }, { label: "Seven day" }],
        readAtMs: 1_790_000_000_000,
      },
    });
    const { container } = render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("100% used");
    const summary = summaryOf(container);
    expect(summary).toContain("5 hours 100%");
    expect(summary).toContain("7 days Unknown");
  });

  it("shows a used-only reading as it is and rejects invalid input", async () => {
    vi.mocked(callAgentd).mockResolvedValue({
      quota: {
        revision: 2, status: "ready",
        windows: [{ label: "Five hour", usedPercent: 97 }, { label: "Seven day", remainingPercent: 101 }],
        readAtMs: 1,
      },
    });
    const { container } = render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("97% used");
    const summary = summaryOf(container);
    expect(summary).toContain("5 hours 97%");
    expect(summary).toContain("7 days Unknown");
  });

  it("says why a refresh read nothing, never as allowance left", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ quota: { revision: 1, status: "unavailable", windows: [], unavailableReason: "unavailable_for_auth" } });
    const { container } = render(<SessionQuotaStrip sessionId="one" connected />);
    await waitFor(() => expect(summaryOf(container)).toContain("This sign-in can't read your plan's allowance."));
    expect(summaryOf(container)).not.toContain("%");
  });

  it("signs in again where the sign-in cannot read the allowance, and leaves a reason its card says to the card", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ quota: { revision: 1, status: "unavailable", windows: [], unavailableReason: "unavailable_for_auth" } });
    const onSignIn = vi.fn();
    const { unmount } = render(<SessionQuotaStrip sessionId="one" connected expanded onSignIn={onSignIn} />);
    fireEvent.click(await screen.findByRole("button", { name: "Sign in again" }));
    expect(onSignIn).toHaveBeenCalledOnce();
    unmount();
    render(<SessionQuotaStrip sessionId="one" connected expanded omitReason="unavailable_for_auth" onSignIn={onSignIn} />);
    await screen.findAllByText("Current allowance unavailable");
    expect(screen.queryByText(/This sign-in can't read/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Sign in again" })).toBeNull();
  });

  it("falls back to the status text when no window is supplied", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ quota: { revision: 1, status: "unavailable", windows: [] } });
    const { container } = render(<SessionQuotaStrip sessionId="one" connected />);
    await screen.findByText("Current allowance unavailable");
    const summary = summaryOf(container);
    expect(summary).toContain("Current allowance unavailable");
    expect(summary).not.toContain("%");
  });

  it("follows the selected locale in the collapsed summary", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ quota: { revision: 2, status: "error", windows: [{ label: "Five hour" }], readAtMs: 1 } });
    const { container } = render(<LocaleProvider locale="zh-Hans"><SessionQuotaStrip sessionId="one" connected /></LocaleProvider>);
    await screen.findByText("刷新失败");
    const summary = summaryOf(container);
    expect(summary).toContain("套餐额度");
    expect(summary).toContain("5 小时 未提供");
    expect(summary).toContain("上次读数");
  });
});
