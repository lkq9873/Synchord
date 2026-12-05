import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ToolActivity } from "../../desktop/src/sessionHydration";
import type { RecordedScope } from "../src/ui/RecordedMedia";
const clipboard = vi.hoisted(() => ({ setStringAsync: vi.fn(async (_text: string) => true) }));
vi.mock("expo-clipboard", () => clipboard);
import { StepsSheet } from "../src/ui/StepsSheet";
import { Language } from "../src/ui/strings";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });
async function render(node: ReactNode) {
  if (!root) { host = document.createElement("div"); document.body.append(host); root = createRoot(host); }
  await act(async () => root!.render(<Language.Provider value="zh-Hans">{node}</Language.Provider>));
}
const button = (label: string) => { const node = [...host.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.getAttribute("aria-label") === label); if (!node) throw new Error(`Button missing: ${label}`); return node; };
const command = (id: string, line: string, description?: string, status: ToolActivity["status"] = "completed"): ToolActivity =>
  ({ id, title: `Bash: ${line}`, kind: "execute", status, detail: { type: "command", command: line, description, output: { text: `out ${id}` }, exit_code: 0 } } as unknown as ToolActivity);
const tools = [command("a", "cargo fmt --all -- --check", "Check the formatting"), command("b", "git status --short --branch")];

// With Claude's phone app: a run's steps in a sheet
// from below, each step its own page, back to the list.
describe("a run's steps in a sheet on Android", () => {
  it("lists the thinking and each step, opens a step's page with what the Agent said, the command in colour and its output, and goes back", async () => {
    await render(<StepsSheet visible title="运行 2 条命令" tools={tools} thought={"**Checking**\n\nFormat first, then the status."} start={{ kind: "list" }} scope={{} as RecordedScope} readsWholeOutput={false} onClose={() => undefined} />);
    expect(host.textContent).toContain("运行 2 条命令");
    expect(button("思考 Checking")).toBeTruthy();
    expect(button("已运行 Check the formatting")).toBeTruthy();
    // A command the Agent said nothing of is its row.
    expect(button("已运行 git status --short --branch")).toBeTruthy();
    await act(async () => button("已运行 Check the formatting").click());
    expect(host.textContent).toContain("说明");
    expect(host.textContent).toContain("Check the formatting");
    expect(host.textContent).toContain("命令");
    expect(host.textContent).toContain("cargo fmt --all -- --check");
    expect(host.textContent).toContain("out a");
    expect(host.textContent).toContain("已完成");
    // The command is coloured by its parts: the name is a Text of its own.
    expect([...host.querySelectorAll("span")].some((node) => node.textContent === "cargo")).toBe(true);
    await act(async () => button("返回").click());
    expect(button("已运行 git status --short --branch")).toBeTruthy();
    await act(async () => button("思考 Checking").click());
    expect(host.textContent).toContain("Format first, then the status.");
  });

  it("opens a lone step straight on its page, closed rather than sent back", async () => {
    await render(<StepsSheet visible title="git status" tools={[tools[1]]} start={{ kind: "step", id: "b" }} scope={{} as RecordedScope} readsWholeOutput={false} onClose={() => undefined} />);
    expect(host.textContent).toContain("out b");
    expect(host.textContent).not.toContain("说明");
    expect(() => button("返回")).toThrow();
    expect(button("关闭")).toBeTruthy();
  });

  // The command can be copied, as on the desktop.
  it("copies the command as shown, and says so", async () => {
    await render(<StepsSheet visible title="git status" tools={[tools[1]]} start={{ kind: "step", id: "b" }} scope={{} as RecordedScope} readsWholeOutput={false} onClose={() => undefined} />);
    await act(async () => button("复制命令").click());
    expect(clipboard.setStringAsync).toHaveBeenCalledWith("git status --short --branch");
    expect(button("已复制")).toBeTruthy();
  });
});
