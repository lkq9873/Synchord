import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { classifyAgentError } from "../../desktop/src/agentErrors";
import type { RenderedTurn } from "../../desktop/src/sessionHydration";
import type { RecordedScope } from "../src/ui/RecordedMedia";
import { Language } from "../src/ui/strings";
import { Turn } from "../src/ui/Thread";
import { TurnErrorActions, type TurnErrorWays } from "../src/ui/TurnNotices";
import * as clipboard from "./clipboardFixture";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); vi.useRealTimers(); });

const turn = (extra: Partial<RenderedTurn>) => ({ turnId: "t", prompt: "Do it", attachments: [], steeredPrompts: [], segments: [], assistantText: "", ...extra } as unknown as RenderedTurn);
const failed = (message: string, extra: Partial<RenderedTurn> = {}) => turn({ terminalStatus: "failed", errorMessage: message, actionableError: classifyAgentError(message), ...extra });
async function render(node: ReactNode, locale: "en" | "zh-Hans" | "ja" = "en") {
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value={locale}>{node}</Language.Provider>));
}
const show = (value: RenderedTurn, { running = false, ways = {}, locale = "en" }: { running?: boolean; ways?: TurnErrorWays; locale?: "en" | "zh-Hans" | "ja" } = {}) =>
  render(<TurnErrorActions.Provider value={ways}><Turn turn={value} scope={{} as RecordedScope} readsWholeOutput={false} running={running} /></TurnErrorActions.Provider>, locale);
const button = (label: string) => [...host.querySelectorAll<HTMLButtonElement>("button")].find((node) => node.getAttribute("aria-label") === label);

// The phone showed only the Agent's raw words (the other interface lane's
// pass of 2026-11-24, item 5); the desktop names the condition and what to do.
it("names a failure as the desktop does, with the Agent's own words folded under its detail", async () => {
  await show(failed("You've hit your session limit · resets 11:10am (Asia/Tokyo)", { assistantText: "Half of it.", segments: [{ type: "text", key: "a", text: "Half of it." }] }));
  const alert = host.querySelector("[role=alert]")!;
  expect(alert.textContent).toContain("Agent quota or rate limit reached");
  // The reply came before the error, and the advice says so first.
  expect(alert.textContent).toContain("The reply above arrived before this error. Check the Agent health windows");
  expect(alert.textContent).not.toContain("You've hit your session limit");
  await act(async () => button("Native detail")!.click());
  expect(alert.textContent).toContain("You've hit your session limit · resets 11:10am (Asia/Tokyo)");
  await act(async () => button("Native detail")!.click());
  expect(alert.textContent).not.toContain("resets 11:10am");
});

it("offers the phone's own sign-in and allowance where they serve, and says the computer's steps are done there", async () => {
  const signIn = vi.fn(), allowance = vi.fn();
  await show(failed("Antigravity is not signed in"), { ways: { signIn, allowance }, locale: "zh-Hans" });
  expect(host.textContent).toContain("需要登录 Antigravity");
  // Its advice points at the button here, not at the desktop's Usage page.
  expect(host.textContent).toContain("点下面的「登录 / 切换账户」");
  expect(host.textContent).not.toContain("用量与账号");
  await act(async () => button("登录 / 切换账户")!.click());
  expect(signIn).toHaveBeenCalledOnce();
  expect(host.textContent).not.toContain("电脑上的 Synchord 里做");

  await show(failed("HTTP 429 Too Many Requests"), { ways: { signIn, allowance }, locale: "zh-Hans" });
  await act(async () => button("上下文和额度")!.click());
  expect(allowance).toHaveBeenCalledOnce();

  // An older desktop serves no sign-in to the phone: the step is the computer's.
  await show(failed("Please run /login"), { locale: "zh-Hans" });
  expect(host.textContent).toContain("需要登录 Agent");
  expect(button("登录 / 切换账户")).toBeUndefined();
  expect(host.textContent).toContain("这些在电脑上的 Synchord 里做。");

  // Rescanning and diagnostics are the desktop's; trying again later is not.
  await show(failed("rpc connection closed"), { ways: { signIn, allowance }, locale: "ja" });
  expect(host.textContent).toContain("Agent のプロトコル処理に失敗しました");
  expect(host.textContent).toContain("これらはコンピューターの Synchord で行います。");
  await show(failed("UNAVAILABLE (code 503): No capacity available for model"), { ways: { signIn, allowance } });
  expect(host.textContent).toContain("The model is out of capacity right now");
  expect(host.textContent).not.toContain("on your computer");
});

it("says a turn waits on the Agent's scheduled retry while it runs, and not once it has ended", async () => {
  const retry = { type: "turn_retry_scheduled", attempt: 1, next_attempt: 2, max_attempts: 5, delay_ms: 29_500, reason: "HTTP 503 service unavailable" } as const;
  await show(turn({ retry }), { running: true, locale: "zh-Hans" });
  expect(host.textContent).toContain("正在等待 Agent 重试");
  expect(host.textContent).toContain("准备第 2/5 次尝试 · 计划等待 30 秒");
  expect(host.textContent).toContain("HTTP 503 service unavailable");
  expect(host.textContent).toContain("你仍然可以停止本轮");
  await show(turn({ retry, terminalStatus: "completed" }));
  expect(host.textContent).not.toContain("Waiting for the Agent to retry");
});

// The desktop copies each message as written, not as drawn (the person's choice for the phone).
it("copies the Agent's reply as written from the button under it, and says so for a moment", async () => {
  vi.useFakeTimers();
  const reply = "Add **one** line:\n\n```ts\nif (stale) return;\n```";
  await show(turn({ assistantText: reply, segments: [{ type: "text", key: "a", text: reply }], terminalStatus: "completed" }), { locale: "zh-Hans" });
  await act(async () => { button("复制消息")!.click(); await Promise.resolve(); });
  expect(clipboard.copied).toBe(reply);
  expect(host.textContent).toContain("已复制");
  await act(async () => { vi.advanceTimersByTime(2100); });
  expect(host.textContent).not.toContain("已复制");
  // Nothing to copy while the reply is still arriving.
  await show(turn({ assistantText: "Half", segments: [{ type: "text", key: "a", text: "Half" }] }), { running: true });
  expect(button("Copy message")).toBeUndefined();
});

it("copies the person's message, its skill first, on a long press", async () => {
  await show(turn({ prompt: "check the  tests\nthen push", skill: { name: "review" } as never, terminalStatus: "completed" }));
  const bubble = [...host.querySelectorAll("span")].find((node) => node.textContent === "/review check the  tests\nthen push")!;
  // Text to hold, not a button to tap.
  expect(button("/review check the  tests\nthen push")).toBeUndefined();
  await act(async () => { bubble.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); await Promise.resolve(); });
  expect(clipboard.copied).toBe("/review check the  tests\nthen push");
  expect(host.textContent).toContain("Copied");
});
