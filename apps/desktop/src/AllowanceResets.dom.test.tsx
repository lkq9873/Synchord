// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AgentErrorNotice } from "./AgentErrorNotice";
import { AllowanceResets } from "./AllowanceResets";
import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import type { AllowanceResets as Held } from "./generated/AllowanceResets";
import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

// As Codex 0.160.0 reports an account holding a reset.
const held: Held = { available: 1, resets: [{ id: "RateLimitResetCredit_40b2", title: "Full reset (Weekly + 5 hr)", description: "Thanks for using Codex!", expiresAtUnixMs: 1_794_003_457_000 }] };
const windows = (fiveHour: number): AgentQuotaWindow[] => [{ label: "Five hour", usedPercent: fiveHour }, { label: "Seven day", usedPercent: 61 }];
const view = (props: Partial<Parameters<typeof AllowanceResets>[0]> = {}) => <LocaleProvider locale="en">
  <AllowanceResets agent="codex" agentName="Codex" held={held} quotas={windows(100)} {...props} />
</LocaleProvider>;

/**
 * When an allowance has run out and the account holds a
 * reset, say so, and let it be used from the usage page. Using one spends
 * what cannot be given back: it is asked twice, and never done unasked.
 */
describe("an account's allowance resets", () => {
  it("names what the account holds, in the Agent's words, and says when one would help", () => {
    render(view());
    expect(screen.getByRole("group", { name: "Allowance resets" }).textContent).toContain("1 available");
    expect(screen.getByText("Full reset (Weekly + 5 hr)")).toBeTruthy();
    expect(screen.getByText("Thanks for using Codex!")).toBeTruthy();
    expect(screen.getByText(/^Expires /)).toBeTruthy();
    expect(screen.getByRole("status").textContent).toBe("Codex's allowance is used up. A reset would restore it now.");
    expect(callAgentd).not.toHaveBeenCalled();
  });

  // The usage page showing the side not in front:
  // the reset spent is that side's account's, through its own service.
  it("spends the reset through the service of the side the page shows", async () => {
    const rpc = vi.fn().mockResolvedValue({ outcome: "reset" });
    render(view({ rpc: rpc as unknown as typeof callAgentd }));
    fireEvent.click(screen.getByRole("button", { name: "Use" }));
    fireEvent.click(screen.getByRole("button", { name: "Use the reset" }));
    await waitFor(() => expect(rpc).toHaveBeenCalledExactlyOnceWith("agent.useAllowanceReset", { agent: "codex", resetId: "RateLimitResetCredit_40b2" }));
    expect(callAgentd).not.toHaveBeenCalled();
  });

  it("uses one only after it is asked a second time, and says what the Agent answered", async () => {
    const onUsed = vi.fn();
    vi.mocked(callAgentd).mockResolvedValue({ outcome: "reset" });
    render(view({ onUsed }));
    fireEvent.click(screen.getByRole("button", { name: "Use" }));
    const confirm = screen.getByRole("alertdialog", { name: "Use this reset?" });
    expect(confirm.textContent).toContain("cannot be undone");
    expect(confirm.textContent).toContain("Now: 5 hours 100% used · 7 days 61% used");
    expect(callAgentd).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(callAgentd).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Use" }));
    fireEvent.click(screen.getByRole("button", { name: "Use the reset" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledExactlyOnceWith("agent.useAllowanceReset", { agent: "codex", resetId: "RateLimitResetCredit_40b2" }));
    expect((await screen.findByText("Used. Codex's allowance was reset.")).getAttribute("role")).toBe("status");
    expect(onUsed).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("warns before a reset is used while no window is used up", () => {
    render(view({ quotas: windows(10) }));
    expect(screen.queryByText(/is used up/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Use" }));
    expect(screen.getByText("No window is used up yet. A reset used now may be wasted.")).toBeTruthy();
  });

  it.each([
    ["nothing_to_reset", "Codex has no window to reset right now. The reset was not used.", "status"],
    ["none_available", "Codex says the account has no reset to use.", "alert"],
    ["already_used", "This reset had already been carried out.", "status"],
  ])("passes on %s as the Agent said it", async (outcome, words, role) => {
    vi.mocked(callAgentd).mockResolvedValue({ outcome });
    render(view());
    fireEvent.click(screen.getByRole("button", { name: "Use" }));
    fireEvent.click(screen.getByRole("button", { name: "Use the reset" }));
    expect((await screen.findByText(words)).getAttribute("role")).toBe(role);
  });

  it("keeps the question open and says why when the attempt failed", async () => {
    vi.mocked(callAgentd).mockRejectedValue(new Error("Codex did not answer in time."));
    const onUsed = vi.fn();
    render(view({ onUsed }));
    fireEvent.click(screen.getByRole("button", { name: "Use" }));
    fireEvent.click(screen.getByRole("button", { name: "Use the reset" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Codex did not answer in time.");
    expect(screen.getByRole("alertdialog")).toBeTruthy();
    expect(onUsed).not.toHaveBeenCalled();
  });

  it("stands one row for a count with no rows, and shows nothing for none", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ outcome: "reset" });
    const { rerender } = render(view({ held: { available: 2, resets: [] } }));
    expect(screen.getByText("2 available")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Use" }));
    fireEvent.click(screen.getByRole("button", { name: "Use the reset" }));
    await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("agent.useAllowanceReset", { agent: "codex" }));
    rerender(view({ held: { available: 0, resets: [] } }));
    expect(screen.queryByRole("group")).toBeNull();
  });

  it("says a reset is held where a turn ended on a spent allowance, and nowhere else", () => {
    const notice = (kind: "quota" | "network", resets: number) => <LocaleProvider locale="zh-Hans">
      <AgentErrorNotice allowanceResets={resets} error={{ kind, issue: kind === "quota" ? "quotaReached" : "providerUnavailable", retryable: false } as never} message="limit" onCheckHealth={() => undefined} />
    </LocaleProvider>;
    const { rerender } = render(notice("quota", 1));
    expect(screen.getByText("账号里有 1 张重置卡可以用。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开用量页面" })).toBeTruthy();
    rerender(notice("quota", 0));
    expect(screen.queryByText(/重置卡/)).toBeNull();
    rerender(notice("network", 1));
    expect(screen.queryByText(/重置卡/)).toBeNull();
  });
});
