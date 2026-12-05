import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PhoneConnection } from "../../../packages/phone-client/connection";
import type { SessionQuota } from "../../desktop/src/generated/SessionQuota";
import { Sheet } from "../src/ui/kit";
import { clockWords, relativeWords } from "../src/ui/time";
import { UsageRing, UsageSheet } from "../src/ui/Usage";
import { Language } from "../src/ui/strings";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });
async function render(node: ReactNode) {
  if (!root) { host = document.createElement("div"); document.body.append(host); root = createRoot(host); }
  await act(async () => root!.render(<Language.Provider value="zh-Hans">{node}</Language.Provider>));
}
const button = (label: string) => { const node = [...host.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.getAttribute("aria-label") === label || item.textContent === label); if (!node) throw new Error(`Button missing: ${label}`); return node; };
const reading = { used: 53_400, size: 200_000, fraction: 0.267 };
const quota = (revision: number, remaining: number): SessionQuota => ({ revision, status: "ready" as never, readAtMs: Date.UTC(2026, 9, 17, 4, 30),
  windows: [{ label: "Five hour", remainingPercent: remaining, resetsAt: new Date(Date.now() + 3 * 3600_000).toISOString() }, { label: "Seven day", remainingPercent: 44 }] });
function client(features: string[], read = vi.fn(async (_sessionId: string, refresh?: boolean) => quota(refresh ? 2 : 1, refresh ? 50 : 82))) {
  return { phone: { snapshot: () => ({ features }), conversations: { quota: () => undefined, loadQuota: read } } as unknown as PhoneConnection, read };
}

// With Claude's phone app: a ring at the conversation's
// top right for its context and allowance.
describe("the conversation's context and allowance on Android", () => {
  it("draws the context window's fill as the ring, and the desktop's gauge with no reading", async () => {
    const press = vi.fn();
    await render(<UsageRing reading={reading} label="上下文和额度" onPress={press} />);
    expect(host.querySelectorAll("circle")).toHaveLength(2);
    expect(host.querySelectorAll("path")).toHaveLength(0);
    await act(async () => button("上下文和额度").click());
    expect(press).toHaveBeenCalledOnce();
    // The ring is the context alone: with no window
    // reported it is the gauge, never an allowance standing in for it.
    await render(<UsageRing label="上下文和额度" onPress={press} />);
    expect(host.querySelectorAll("path")).toHaveLength(2);
  });

  it("asks the desktop when opened, shows each window's used share and reset, and asks again on request", async () => {
    const f = client(["runs", "quota"]);
    await render(<UsageSheet client={f.phone} sessionId="s1" agentName="Codex" reading={reading} visible onClose={() => undefined} />);
    expect(f.read).toHaveBeenCalledWith("s1", false);
    expect(host.textContent).toContain("53k / 200k（27%）");
    expect(host.textContent).toContain("窗口还剩 147k");
    expect(host.textContent).toContain("订阅用量 · Codex");
    expect(host.textContent).toContain("5 小时");
    expect(host.textContent).toContain("18%");
    expect(host.textContent).toContain("7 天");
    expect(host.textContent).toContain("56%");
    // Hermes has no Intl.RelativeTimeFormat (testing/hermes.ts): the reset
    // and the time read are the phone's own words.
    expect(host.textContent).toMatch(/3\s?小时后重置/);
    expect(host.textContent).toMatch(/报告于 \S+/);
    await act(async () => button("重新读取").click());
    expect(f.read).toHaveBeenLastCalledWith("s1", true);
    expect(host.textContent).toContain("50%");
  });

  it("says when an Agent reports no context window, and when the desktop cannot send an allowance yet", async () => {
    const f = client(["runs"]);
    await render(<UsageSheet client={f.phone} sessionId="s1" agentName="Antigravity" visible onClose={() => undefined} />);
    expect(host.textContent).toContain("Antigravity 不报告上下文窗口");
    expect(host.textContent).toContain("电脑上的 Synchord 还不能把额度发到手机");
    expect(f.read).not.toHaveBeenCalled();
  });

  it("says a missing reading as none read, never as an allowance used up", async () => {
    const f = client(["quota"], vi.fn(async () => null));
    await render(<UsageSheet client={f.phone} sessionId="s1" agentName="Muse Code" visible onClose={() => undefined} />);
    expect(host.textContent).toContain("还没有读取");
    expect(host.textContent).not.toContain("%");
    expect(button("读取额度")).toBeTruthy();
  });

  // 正在读取… once stood above the failure.
  it("says a failed reading failed, not that it is still reading", async () => {
    const f = client(["quota"], vi.fn(async () => { throw new Error("Synchord could not complete this request. Check the desktop."); }));
    await render(<UsageSheet client={f.phone} sessionId="s1" agentName="Antigravity" visible onClose={() => undefined} />);
    expect(host.textContent).toContain("Check the desktop");
    expect(host.textContent).not.toContain("正在读取");
    expect(host.textContent).toContain("还没有读取");
  });

  it("words a reset and a reading's time in each language, by hand", () => {
    const now = new Date(2026, 10, 14, 16, 29).getTime();
    expect(relativeWords("zh-Hans").format(3, "hour")).toBe("3 小时后");
    expect(relativeWords("en").format(1, "hour")).toBe("in 1 hour");
    expect(relativeWords("en").format(-5, "minute")).toBe("5 minutes ago");
    expect(relativeWords("ja").format(2, "day")).toBe("2日後");
    expect(clockWords("zh-Hans", new Date(2026, 10, 14, 9, 5).getTime(), now)).toBe("9:05");
    expect(clockWords("en", new Date(2026, 10, 13, 23, 30).getTime(), now)).toBe("Nov 13, 23:30");
    expect(clockWords("ja", new Date(2025, 0, 2, 8, 0).getTime(), now)).toBe("2025年1月2日 8:00");
  });

  // Tapping the ring closed the app. Whatever fails to draw in
  // a sheet is said there, and the sheet still closes.
  it("says in a sheet what failed to draw, and still closes, instead of closing the app", async () => {
    const quiet = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const close = vi.fn();
    function Broken(): never { throw new TypeError("Intl.RelativeTimeFormat is not a constructor"); }
    await render(<Sheet visible title="上下文和额度" onClose={close} closeLabel="关闭"><Broken /></Sheet>);
    expect(host.textContent).toContain("这里没能显示：Intl.RelativeTimeFormat is not a constructor");
    expect(host.textContent).toContain("上下文和额度");
    await act(async () => button("关闭").click());
    expect(close).toHaveBeenCalledOnce();
    quiet.mockRestore();
  });
});
