import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { RenderedTurn, TurnSegment } from "../../desktop/src/sessionHydration";
import type { RecordedScope } from "../src/ui/RecordedMedia";
import { Language } from "../src/ui/strings";
import { Turn } from "../src/ui/Thread";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });

const DIFF = ["diff --git a/src/app.ts b/src/app.ts", "--- a/src/app.ts", "+++ b/src/app.ts", "@@ -1,2 +1,3 @@", " const a = 1;", "-const b = 2;", "+const b = 3;", "+const c = 4;"].join("\n");
const turn = (extra: Partial<RenderedTurn>) => ({ turnId: "t", prompt: "Do it", attachments: [], steeredPrompts: [], segments: [], assistantText: "", ...extra } as unknown as RenderedTurn);

async function show(shown: RenderedTurn, running = false) {
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value="en"><Turn turn={shown} scope={{} as RecordedScope} readsWholeOutput={false} running={running} /></Language.Provider>));
}
const labels = () => Array.from(host.querySelectorAll("button")).map((button) => button.getAttribute("aria-label"));
const press = (label: string) => act(async () => (Array.from(host.querySelectorAll("button")).find((button) => button.getAttribute("aria-label") === label) as HTMLButtonElement).click());

// A turn's changes take room while it runs; show them
// once it has ended. The desktop's rule, on the phone.
it("shows a turn's changes only once it has ended, as one line that opens to files and their patches", async () => {
  await show(turn({ diff: { text: DIFF } }), true);
  expect(labels()).toEqual([]);
  await show(turn({ diff: { text: DIFF } }));
  expect(labels()).toEqual(["Changes this turn · 1 file"]);
  expect(host.textContent).toContain("+2");
  expect(host.textContent).not.toContain("const c = 4;");
  await press("Changes this turn · 1 file");
  expect(labels()).toContain("src/app.ts · Modified");
  await press("src/app.ts · Modified");
  expect(host.textContent).toContain("+const c = 4;");
});

it("counts a file edited twice once", async () => {
  await show(turn({ diff: { text: `${DIFF}\n${DIFF.replace("const c = 4;", "const d = 5;")}` } }));
  expect(labels()).toEqual(["Changes this turn · 1 file"]);
  expect(host.textContent).toContain("+4");
  await press("Changes this turn · 1 file");
  await press("src/app.ts · Modified");
  expect(host.textContent).toContain("+const c = 4;");
  expect(host.textContent).toContain("+const d = 5;");
});

it("gives no totals for a partial diff, and says so", async () => {
  await show(turn({ diff: { text: DIFF, omittedBytes: 2048 } }));
  expect(labels()).toEqual(["Changes this turn"]);
  expect(host.textContent).not.toContain("+2");
  await press("Changes this turn");
  expect(host.textContent).toContain("This recorded diff is partial");
});

it("says what a command did in Git, opening only an https pull request", async () => {
  const tool = (url: string): TurnSegment => ({ type: "tool", key: "tool:c", tool: { id: "c", title: "git commit", kind: "execute", status: "completed", detail: {
    type: "command", command: "git commit -m x", gitOperation: {
      commit: { sha: "50b401c0ffee50b401c0ffee", kind: "committed", branch: "probe" }, push: { branch: "probe" },
      pullRequest: { number: 12, action: "created", url },
    } } } } as unknown as TurnSegment);
  await show(turn({ segments: [tool("https://example.com/pull/12")] }));
  await press("git commit -m x · Completed");
  expect(host.textContent).toContain("Git · Committed 50b401c0ffee on probe · Pushed probe · Pull request #12 created");
  expect(host.querySelector('[role="link"]')).not.toBeNull();
  await show(turn({ segments: [tool("javascript:alert(1)")] }));
  await press("git commit -m x · Completed");
  expect(host.textContent).toContain("Pull request #12 created");
  expect(host.querySelector('[role="link"]')).toBeNull();
});
