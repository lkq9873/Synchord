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

const step = (id: string): TurnSegment => ({ type: "tool", key: `tool:${id}`, tool: { id, title: id, kind: "execute", status: "completed" } } as unknown as TurnSegment);
const thought: TurnSegment = { type: "thought", key: "th", text: "Check the assumptions." };
const answer: TurnSegment = { type: "text", key: "answer", text: "All done." };

async function show(turn: Partial<RenderedTurn>, running = false) {
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  const whole = { turnId: "t", prompt: "Do it", attachments: [], steeredPrompts: [], segments: [], assistantText: "", ...turn } as unknown as RenderedTurn;
  await act(async () => root!.render(<Language.Provider value="en"><Turn turn={whole} scope={{} as RecordedScope} readsWholeOutput={false} running={running} /></Language.Provider>));
}
const labels = () => Array.from(host.querySelectorAll("button")).map((button) => button.getAttribute("aria-label"));

// The desktop's fold on the phone: a turn that ended
// on its answer folds its work under its duration line, which opens it.
it("folds a finished turn's work under its duration, its answer left open, and opens it on a press", async () => {
  await show({ segments: [thought, step("cargo test"), answer], assistantText: "All done.", terminalStatus: "completed", timing: { startedAtUnixMs: 1, elapsedMs: 125_000 } });
  // The answer's copy stays under it, folded or not.
  expect(labels()).toEqual(["Worked for 2m 5s", "Copy message"]);
  expect(host.textContent).toContain("All done.");
  await act(async () => (host.querySelector("button") as HTMLButtonElement).click());
  expect(labels()).toEqual(["Worked for 2m 5s", "Thinking Check the assumptions.", "1 command · Completed", "Copy message"]);
});

it("keeps a turn at work, a stopped one and one that did not end on words open", async () => {
  await show({ segments: [step("a"), answer], assistantText: "All done." }, true);
  expect(labels()).toEqual(["a · Completed"]);
  // Ended, its words can be copied (not while they still arrive).
  await show({ segments: [step("a"), answer], assistantText: "All done.", terminalStatus: "cancelled" });
  expect(labels()).toEqual(["a · Completed", "Copy message"]);
  await show({ segments: [answer, step("a")], assistantText: "All done.", terminalStatus: "completed" });
  expect(labels()).toEqual(["a · Completed", "Copy message"]);
});

// A running /compact must not read as words sent for an answer: it was stopped as one.
it("says a compaction is one while it runs and how it ended", async () => {
  await show({ prompt: "/compact" }, true);
  expect(host.textContent).toContain("Compacting the context");
  await show({ prompt: "/compact", terminalStatus: "completed" });
  expect(host.textContent).toContain("Context compacted.");
  await show({ prompt: "/compact", terminalStatus: "cancelled" });
  expect(host.textContent).toContain("The compaction did not finish");
});
