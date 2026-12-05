import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PhoneConnection } from "../../../packages/phone-client/connection";
import { PhoneSessionResults } from "../../../packages/phone-client/results";
import { SubagentsSheet } from "../src/ui/Subagents";
import { Language } from "../src/ui/strings";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); vi.useRealTimers(); });
const child = { id: "child-1", parentId: "s1", name: "file counter", taskId: "task-1", status: "running",
  lastMessage: { id: "m2", turnId: "t", kind: "assistant_message", text: "There are **42** files.", contentOmitted: false } };
const codexChild = { id: "codex-child", parentId: "s1", agentPath: "/root/explorer", status: "idle" };
function fixture() {
  const rpc = vi.fn(async (method: string, params: Record<string, unknown>): Promise<unknown> => method === "session.subagents.list"
    ? { subagents: [child, codexChild], subagentsOmitted: false }
    : { subagent: params.subagentId === "child-1" ? child : codexChild, itemsOmitted: false,
      items: [{ id: "m1", turnId: "t", kind: "user_message", text: "Count the files in src", contentOmitted: false }, { id: "t1", turnId: "t", kind: "tool", text: "find src -type f | wc -l", contentOmitted: false }, child.lastMessage] });
  const client = { generation: 1, open: true, results: (sessionId: string) => new PhoneSessionResults(sessionId, async <T,>(method: string, params: Record<string, unknown>) => await rpc(method, params) as T) } as unknown as PhoneConnection;
  return { client, rpc };
}
async function render(node: ReactNode) {
  if (!root) { host = document.createElement("div"); document.body.append(host); root = createRoot(host); }
  await act(async () => root!.render(<Language.Provider value="zh-Hans">{node}</Language.Provider>));
}
const button = (label: string) => { const node = [...host.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.getAttribute("aria-label") === label); if (!node) throw new Error(`Button missing: ${label}`); return node; };

// The desktop's Subagents tab on the phone too.
describe("a conversation's subagents on Android", () => {
  it("lists them when opened, then shows one's own conversation, read-only, pointing to Tasks for its controls", async () => {
    const f = fixture();
    await render(<SubagentsSheet client={f.client} sessionId="s1" agentName="Claude Code" visible={false} onClose={() => undefined} />);
    expect(f.rpc).not.toHaveBeenCalled();
    await render(<SubagentsSheet client={f.client} sessionId="s1" agentName="Claude Code" visible onClose={() => undefined} />);
    expect(f.rpc).toHaveBeenCalledWith("session.subagents.list", { sessionId: "s1" });
    expect(host.textContent).toContain("file counter");
    expect(host.textContent).toContain("运行中");
    // The path names one that has no name, as on the desktop.
    expect(host.textContent).toContain("/root/explorer");
    await act(async () => button("file counter").click());
    expect(f.rpc).toHaveBeenLastCalledWith("session.subagents.read", { sessionId: "s1", subagentId: "child-1" });
    expect(host.textContent).toContain("Count the files in src");
    expect(host.textContent).toContain("find src -type f | wc -l");
    // Its reply is Markdown, drawn as such.
    expect(host.textContent).toContain("There are 42 files.");
    expect(host.textContent).not.toContain("**42**");
    expect(host.textContent).toContain("要停下它或给它留言，到「任务」里。");
    expect(host.querySelector("textarea, input")).toBeNull();
    // One with no task of its own is the Agent's record alone.
    await act(async () => button("全部子代理").click());
    await act(async () => button("/root/explorer").click());
    expect(host.textContent).toContain("这里不能给它发消息");
  });

  it("says what failed and reads again only when asked", async () => {
    const f = fixture();
    f.rpc.mockRejectedValueOnce(new Error("The service is not connected."));
    await render(<SubagentsSheet client={f.client} sessionId="s1" agentName="Codex" visible onClose={() => undefined} />);
    expect(host.textContent).toContain("The service is not connected.");
    expect(f.rpc).toHaveBeenCalledTimes(1);
    await act(async () => button("重试").click());
    expect(f.rpc).toHaveBeenCalledTimes(2);
    expect(host.textContent).toContain("file counter");
  });
});
