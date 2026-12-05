import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PhoneConnection } from "../../../packages/phone-client/connection";
import { PhoneRpcError } from "../../../packages/phone-client/gateway";
import type { PhoneAccount, PhoneSignIn } from "../../desktop/src/phoneContract";
import { AccountsSection } from "../src/ui/Accounts";
import { Language } from "../src/ui/strings";
import { copied } from "./clipboardFixture";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); vi.useRealTimers(); });
async function render(node: ReactNode) {
  if (!root) { host = document.createElement("div"); document.body.append(host); root = createRoot(host); }
  await act(async () => root!.render(<Language.Provider value="zh-Hans">{node}</Language.Provider>));
}
const button = (label: string) => {
  const node = [...host.querySelectorAll<HTMLElement>("button, [role=button]")].find((item) => item.getAttribute("aria-label")?.split(", ")[0] === label || item.textContent === label);
  if (!node) throw new Error(`Button missing: ${label}: ${host.textContent}`); return node;
};
const type = async (text: string) => {
  const field = host.querySelector("input")!;
  await act(async () => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field, text); field.dispatchEvent(new Event("input", { bubbles: true })); });
};
const account = (agent: PhoneAccount["agent"], value: Partial<PhoneAccount>): PhoneAccount => ({
  agent, name: agent, available: true, auth: "signed_in", signIn: true, live: 0, ...value });

function client(features = ["sessions", "operations", "accounts"]) {
  const accounts: Record<string, PhoneAccount> = {
    codex: account("codex", { account: { email: "person@example.invalid" }, subscription: "ChatGPT Plus" }),
    antigravity: account("antigravity", { auth: "signed_out", live: 1 }),
  };
  let screen: PhoneSignIn = { flowId: "flow", agent: "antigravity", text: "", links: [], state: "running" };
  const calls: string[] = [];
  const api = {
    account: vi.fn(async (agent: string) => { calls.push(`account ${agent}`); return accounts[agent]; }),
    start: vi.fn(async (agent: string, closeLive?: boolean) => { calls.push(`start ${agent} ${closeLive}`); return "flow"; }),
    read: vi.fn(async () => screen),
    type: vi.fn(async () => undefined),
    cancel: vi.fn(async () => undefined),
  };
  const agents = [{ id: "codex", available: true }, { id: "antigravity", available: true }, { id: "grok", available: false }];
  const phone = { snapshot: () => ({ features }), accounts: api,
    conversations: { loadAgents: async () => agents },
  } as unknown as PhoneConnection;
  return { phone, api, calls, accounts, agents, show(value: Partial<PhoneSignIn>) { screen = { ...screen, ...value }; } };
}

// Asked for from the phone on 2026-11-13. Each
// Agent's account in Settings, and the desktop's own sign-in run from here.
describe("accounts on Android", () => {
  it("lists the desktop's Agents with their accounts, read one after another", async () => {
    const f = client();
    await render(<AccountsSection client={f.phone} connected />);
    expect(f.calls).toEqual(["account codex", "account antigravity"]);
    expect(host.textContent).toContain("账号");
    expect(host.textContent).toContain("person@example.invalid · ChatGPT Plus");
    expect(host.textContent).toContain("需要登录");
    expect(host.textContent).not.toContain("Grok Build");
  });

  it("opening Settings again within five minutes starts no Agent's CLI again; 重新读取 does", async () => {
    const f = client();
    await render(<AccountsSection client={f.phone} connected />);
    await act(async () => root!.unmount()); root = undefined;
    await render(<AccountsSection client={f.phone} connected />);
    expect(f.calls).toEqual(["account codex", "account antigravity"]);
    expect(host.textContent).toContain("person@example.invalid · ChatGPT Plus");
    await act(async () => button("Codex").click());
    await act(async () => button("重新读取").click());
    expect(f.calls).toEqual(["account codex", "account antigravity", "account codex"]);
  });

  it("signs in from the phone: closes running conversations first, opens its link, sends the pasted code, then reads the account again", async () => {
    vi.useFakeTimers();
    const f = client();
    await render(<AccountsSection client={f.phone} connected />);
    await act(async () => button("Antigravity").click());
    expect(host.textContent).toContain("Antigravity 有 1 个对话在运行");
    expect(host.textContent).toContain("只能用 5 分钟");
    f.show({ text: "Antigravity sign-in from another device. Its link follows.\nOpen this link…\nhttps://accounts.google.com/o/oauth2/v2/auth?x=1", links: ["https://accounts.google.com/o/oauth2/v2/auth?x=1"] });
    await act(async () => button("停掉对话并登录").click());
    expect(f.api.start).toHaveBeenCalledWith("antigravity", true);
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    expect(host.textContent).toContain("正在登录");
    expect(host.textContent).toContain("Its link follows.");
    await act(async () => button("复制").click());
    expect(copied).toBe("https://accounts.google.com/o/oauth2/v2/auth?x=1");
    expect(button("打开登录链接")).toBeTruthy();
    await type(" 4/fixture-code ");
    await act(async () => button("提交").click());
    expect(f.api.type).toHaveBeenCalledWith("flow", " 4/fixture-code ");
    expect(host.textContent).toContain("已提交");
    f.accounts.antigravity = account("antigravity", { account: { email: "other@example.invalid" } });
    f.show({ state: "succeeded", exitCode: 0 });
    await act(async () => { await vi.advanceTimersByTimeAsync(1100); });
    expect(host.textContent).toContain("登录完成");
    expect(f.calls.at(-1)).toBe("account antigravity");
    expect(host.textContent).toContain("other@example.invalid");
    expect(f.api.cancel).not.toHaveBeenCalled();
  });

  it("says why the desktop refused, and closing the sheet withdraws a sign-in still running", async () => {
    vi.useFakeTimers();
    const f = client();
    f.api.start.mockRejectedValueOnce(new PhoneRpcError(-32016, "an authentication terminal is already open for this Agent"));
    await render(<AccountsSection client={f.phone} connected />);
    await act(async () => button("Codex").click());
    await act(async () => button("登录 / 切换账户").click());
    expect(f.api.start).toHaveBeenCalledWith("codex", false);
    expect(host.textContent).toContain("电脑上已经开着这个 Agent 的登录窗口");
    await act(async () => button("登录 / 切换账户").click());
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    await act(async () => button("关闭").click());
    expect(f.api.cancel).toHaveBeenCalledWith("flow");
  });

  // Measured on the phone's own terminal, 2026-11-13: Muse Code polls only
  // after an Enter; Codex shows a code for its page and waits.
  it("asks each Agent's sign-in for what it wants: Muse Code an Enter, Codex nothing typed", async () => {
    vi.useFakeTimers();
    const f = client();
    f.agents.push({ id: "muse", available: true });
    f.accounts.muse = account("muse", { auth: "signed_out" });
    await render(<AccountsSection client={f.phone} connected />);
    await act(async () => button("Muse Code").click());
    expect(host.textContent).toContain("再点「继续」");
    f.show({ agent: "muse", text: "Open this page to sign in:\n  https://auth.meta.com/oauth/device/?code=ABCD-EFGH\nPress Enter to open it in your browser:", links: ["https://auth.meta.com/oauth/device/?code=ABCD-EFGH"] });
    await act(async () => button("登录 / 切换账户").click());
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    expect(host.querySelector("input")).toBeNull();
    await act(async () => button("继续").click());
    expect(f.api.type).toHaveBeenCalledWith("flow", "");
    expect(host.textContent).toContain("已按回车");
    await act(async () => button("关闭").click());

    f.show({ agent: "codex", text: "Enter this one-time code ABCD-EFGH", links: ["https://auth.openai.com/codex/device"] });
    await act(async () => button("Codex").click());
    await act(async () => button("登录 / 切换账户").click());
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    expect(host.textContent).toContain("填好后这里会自己完成");
    expect(host.querySelector("input")).toBeNull();
    expect(() => button("提交")).toThrow();
    expect(button("取消登录")).toBeTruthy();
  });

  // After a sign-in from the phone: no sign that it had worked.
  // The phone away in the browser drops its connection; the sheet's reads
  // stopped there and it stood at 正在登录… after the desktop had finished.
  it("keeps asking when a read fails, as with the phone away in the browser, then says plainly that it signed in and as whom", async () => {
    vi.useFakeTimers();
    const f = client();
    f.show({ agent: "codex", text: "Enter this one-time code ABCD-EFGH", links: ["https://auth.openai.com/codex/device"] });
    await render(<AccountsSection client={f.phone} connected />);
    await act(async () => button("Codex").click());
    f.api.read.mockRejectedValueOnce(new Error("The phone connection is not open."));
    await act(async () => button("登录 / 切换账户").click());
    await act(async () => { await vi.advanceTimersByTimeAsync(400); });
    expect(f.api.read).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("正在登录");
    expect(host.textContent).not.toContain("not open");
    f.accounts.codex = account("codex", { account: { email: "other@example.invalid" } });
    f.show({ state: "succeeded", exitCode: 0 });
    await act(async () => { await vi.advanceTimersByTimeAsync(1100); });
    expect(host.textContent).toContain("登录完成");
    expect(host.textContent).toContain("现在登录的是 other@example.invalid");
    expect(host.textContent).not.toContain("打开登录链接");
    expect(host.textContent).not.toContain("电脑上的登录画面");
    await act(async () => button("完成").click());
    expect(f.api.cancel).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("Codex 账号");
  });

  it("says a sign-in the desktop no longer has is over, and reads the account again", async () => {
    vi.useFakeTimers();
    const f = client();
    await render(<AccountsSection client={f.phone} connected />);
    await act(async () => button("Codex").click());
    f.api.read.mockRejectedValue(new PhoneRpcError(-32004, "This sign-in is over. Start it again."));
    await act(async () => button("登录 / 切换账户").click());
    await act(async () => { await vi.advanceTimersByTimeAsync(2500); });
    expect(f.api.read).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("这次登录已经结束");
    expect(f.calls.at(-1)).toBe("account codex");
    expect(button("重新登录")).toBeTruthy();
    await act(async () => button("关闭").click());
    expect(f.api.cancel).not.toHaveBeenCalled();
  });

  it("asks for a newer desktop where it cannot sign in from the phone", async () => {
    const f = client(["sessions", "operations"]);
    await render(<AccountsSection client={f.phone} connected />);
    expect(host.textContent).toContain("电脑上的 Synchord 需要更新");
    expect(f.api.account).not.toHaveBeenCalled();
  });

  // Phase 4: WSL's and Windows' services at once. One side's accounts at a
  // time, as the desktop's Usage and accounts shows them; its sign-in there.
  it("shows one side's accounts at a time where the desktop runs both, and signs in on the side shown", async () => {
    const f = client(["sessions", "operations", "accounts", "sides"]);
    const sides = [{ side: "wsl", connected: true }, { side: "windows", connected: true }];
    const sideCalls: string[] = [];
    Object.assign(f.phone, { snapshot: () => ({ features: ["sessions", "operations", "accounts", "sides"], state: { service: { connected: true, connectionId: "c", sides } } }) });
    Object.assign(f.api, {
      agents: vi.fn(async (side: string) => { sideCalls.push(`agents ${side}`); return side === "windows" ? [{ id: "codex", available: true }] : f.agents; }),
      account: vi.fn(async (agent: string, side?: string) => { sideCalls.push(`account ${agent} ${side}`);
        return side === "windows" ? account("codex", { account: { email: "windows@example.invalid" } }) : f.accounts[agent]; }),
    });
    await render(<AccountsSection client={f.phone} connected />);
    expect(sideCalls).toEqual(["agents wsl", "account codex wsl", "account antigravity wsl"]);
    expect(host.textContent).toContain("person@example.invalid");
    await act(async () => (host.querySelector('[aria-label="Windows"]') as HTMLElement).click());
    expect(sideCalls.slice(3)).toEqual(["agents windows", "account codex windows"]);
    expect(host.textContent).toContain("windows@example.invalid");
    expect(host.textContent).not.toContain("Antigravity");
    await act(async () => button("Codex").click());
    expect(host.textContent).toContain("Windows");
    await act(async () => button("登录 / 切换账户").click());
    expect(f.api.start).toHaveBeenCalledWith("codex", false, "windows");
  });

  // The person chose B of three pictures: each Agent's mark, the window nearest its limit on the right, all of them inside.
  it("shows on each row the window nearest its limit, a tag where it is not signed in, and nothing made up where none was measured", async () => {
    const f = client();
    f.accounts.codex = account("codex", { account: { email: "person@example.invalid" }, subscription: "ChatGPT Plus",
      quotas: [{ label: "Five hour", usedPercent: 12 }, { label: "Seven day", remainingPercent: 9 }, { label: "Extra usage" }] });
    f.accounts.antigravity = account("antigravity", { auth: "signed_out", quotas: [], quotasUnavailableReason: "unavailable_for_auth" });
    f.accounts.claude = account("claude", { auth: "unknown", quotas: [{ label: "Extra usage" }] });
    f.agents.push({ id: "claude", available: true });
    await render(<AccountsSection client={f.phone} connected />);
    const row = (name: string) => button(name);
    expect(row("Codex").getAttribute("aria-label")).toBe("Codex, person@example.invalid · ChatGPT Plus, 7 天 已用 91%");
    expect(row("Codex").textContent).toContain("7 天91%");
    expect(row("Codex").textContent).not.toContain("12%");
    expect(row("Antigravity").textContent).toBe("Antigravity需要登录");
    // Signed-in state unknown and no window measured: the desktop's words, and no 0%.
    expect(row("Claude Code").textContent).toBe("Claude Code登录状态未提供");
    expect(host.textContent).not.toContain("0%");
  });

  it("shows an account from an older desktop as before, with no windows", async () => {
    const f = client();
    await render(<AccountsSection client={f.phone} connected />);
    expect(button("Codex").textContent).toBe("Codexperson@example.invalid · ChatGPT Plus");
    await act(async () => button("Codex").click());
    expect(host.textContent).not.toContain("订阅用量");
  });

  it("opens every window of the account as the desktop's Usage card has them, and says why there are none", async () => {
    const f = client();
    const soon = new Date(Date.now() + 3 * 3600_000).toISOString();
    f.accounts.codex = account("codex", { account: { email: "person@example.invalid" }, quotasObservedAtMs: new Date(2026, 10, 24, 9, 5).getTime(),
      quotas: [{ label: "Seven day · Opus", usedPercent: 73 }, { label: "Five hour · Opus", usedPercent: 12, resetsAt: soon }, { label: "Extra usage" }] });
    await render(<AccountsSection client={f.phone} connected />);
    await act(async () => button("Codex").click());
    const text = host.textContent!.slice(host.textContent!.indexOf("订阅用量"));
    expect(text).toContain("订阅用量");
    // Shorter first within a group (the desktop's order), each with its share; the one given nothing named once, below.
    expect(text.indexOf("5 小时 · Opus")).toBeGreaterThan(0);
    expect(text.indexOf("5 小时 · Opus")).toBeLessThan(text.indexOf("7 天 · Opus"));
    expect(text).toContain("3 小时后重置");
    expect(text).toContain("12%");
    expect(text).toContain("73%");
    expect(text).toContain("额外用量 未提供");
    expect(text).toMatch(/报告/);

    for (const [value, words] of [
      [{ quotas: [], quotasUnavailableReason: "timed_out" }, "读取额度超时。"],
      [{ quotas: [], quotasUnavailableReason: "unavailable_for_auth", authMethod: "API key" }, "Claude Code 不提供套餐额度"],
      [{ quotas: [] }, "没有报告额度"],
    ] as const) {
      await act(async () => button("关闭").click());
      f.accounts.codex = account("codex", value as Partial<PhoneAccount>);
      await act(async () => button("Codex").click());
      await act(async () => button("重新读取").click());
      expect(host.textContent, words).toContain(words);
    }
    // Signed out, the sign-in is the answer: no allowance card.
    await act(async () => button("关闭").click());
    f.accounts.antigravity = account("antigravity", { auth: "signed_out", quotas: [], quotasUnavailableReason: "unavailable_for_auth" });
    await act(async () => button("Antigravity").click());
    await act(async () => button("重新读取").click());
    expect(host.textContent).not.toContain("订阅用量");
  });
});
