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

const step = (id: string, kind: string, status = "completed"): TurnSegment => ({ type: "tool", key: `tool:${id}`, tool: { id, title: id, kind, status } } as unknown as TurnSegment);
const thought = (key: string): TurnSegment => ({ type: "thought", key, text: "Check the assumptions." });
const turn = (segments: TurnSegment[]) => ({ turnId: "t", prompt: "Do it", attachments: [], steeredPrompts: [], segments, assistantText: "" } as unknown as RenderedTurn);

async function show(segments: TurnSegment[]) {
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value="en"><Turn turn={turn(segments)} scope={{} as RecordedScope} readsWholeOutput={false} /></Language.Provider>));
}
const labels = () => Array.from(host.querySelectorAll("button")).map((button) => button.getAttribute("aria-label"));

// A row for each command is long. The desktop's rule
// (`turnWork.ts`), on the phone: a run of steps is one line, what was done,
// with the thinking it began with as one quiet line above it (D);
// a tap opens the steps in a sheet from below, as Claude's phone app does.
it("folds a run of steps into one line, its thinking a line above it, and opens them in a sheet", async () => {
  await show([thought("a"), step("git status", "execute"), step("README.md", "read"), thought("b"),
    { type: "text", key: "said", text: "Now the next part." }, step("alone", "execute")]);
  expect(labels()).toEqual(["Thinking Check the assumptions.", "1 read · 1 command · Completed", "Thinking Check the assumptions.", "alone · Completed"]);
  await act(async () => (host.querySelectorAll("button")[1] as HTMLButtonElement).click());
  expect(host.querySelector("[role=dialog]")).toBeTruthy();
  expect(labels()).toEqual(expect.arrayContaining(["Thinking Check the assumptions.", "Ran git status", "Read README.md"]));
});

it("begins a new line at each thought that follows steps, and folds one step with its thought", async () => {
  await show([step("a", "read"), step("b", "read"), thought("x"), step("c", "execute"), thought("y"), step("d", "search"), step("e", "search")]);
  expect(labels()).toEqual(["2 reads · Completed", "Thinking Check the assumptions.", "1 command · Completed", "Thinking Check the assumptions.", "2 searches · Completed"]);
});

// Claude Code and Grok Build say what each command is for; the line says
// that, and the command is there when the step is opened.
it("names a step by what the Agent said it is for", async () => {
  const described = (id: string, description: string | undefined, status = "completed"): TurnSegment => ({ type: "tool", key: `tool:${id}`,
    tool: { id, title: `Bash: ${id}`, kind: "execute", status, detail: { type: "command", command: id, description, output: { text: "ok" } } } } as unknown as TurnSegment);
  await show([described("cargo fmt --check", "Check the formatting"), described("git status --short", undefined), described("cargo test", "Run the tests", "in_progress")]);
  expect(labels()).toEqual(["Run the tests (3 commands) · Running"]);
  await act(async () => (host.querySelector("button") as HTMLButtonElement).click());
  expect(labels()).toEqual(expect.arrayContaining(["Ran Check the formatting", "Ran git status --short"]));
  const opened = [...host.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.getAttribute("aria-label") === "Ran Check the formatting")!;
  await act(async () => opened.click());
  expect(host.textContent).toContain("cargo fmt --check");
  expect(host.textContent).toContain("Check the formatting");
});

it("is the step at work while one runs, with what failed", async () => {
  await show([step("a", "execute", "failed"), step("b", "read"), step("cargo test", "execute", "in_progress")]);
  expect(labels()).toEqual(["cargo test (1 read · 2 commands) · 1 failed · Running"]);
  expect(host.textContent).toContain("step 3");
});

// What is sent into a running turn showed at the top of
// the turn, as if it had not gone; it belongs where it landed, with the
// Agent's next words under it. It also ends a run of steps.
it("draws what was sent into the turn where it landed, between the Agent's parts", async () => {
  await show([{ type: "text", key: "a", text: "Looking at the first file." }, step("one", "read"), step("two", "read"),
    { type: "steered", key: "steered:5", prompt: "use the other file" }, step("three", "read"), { type: "text", key: "b", text: "All green." }]);
  const said = host.textContent ?? "";
  expect(said.indexOf("Do it")).toBeLessThan(said.indexOf("Looking at the first file."));
  expect(said.indexOf("Looking at the first file.")).toBeLessThan(said.indexOf("use the other file"));
  expect(said.indexOf("use the other file")).toBeLessThan(said.indexOf("All green."));
  expect(said.match(/use the other file/g)).toHaveLength(1);
  expect(labels()).toEqual(["2 reads · Completed", "three · Completed"]);
});

// The command a message was sent with leads its words in
// bold inside the bubble, as on the desktop, instead of a tag above it.
it("leads a sent message's words with its command in bold, inside the bubble", async () => {
  const review = { reference: { sessionId: "s", id: "native:review" }, name: "review", kind: "command_or_skill" as const };
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  const sent = { ...turn([{ type: "steered", key: "steered:2", prompt: "", skill: { ...review, name: "compact" } }, { type: "text", key: "a", text: "Done." }]), prompt: "the parser", skill: review } as RenderedTurn;
  await act(async () => root!.render(<Language.Provider value="en"><Turn turn={sent} scope={{} as RecordedScope} readsWholeOutput={false} /></Language.Provider>));
  const bold = Array.from(host.querySelectorAll("span")).filter((node) => node.style.fontWeight === "600").map((node) => node.textContent);
  expect(bold).toEqual(["/review", "/compact"]);
  // Bold and words are one bubble's text: "/review the parser".
  expect(host.textContent).toContain("/review the parser");
  expect(host.textContent).not.toContain("/compact ");
});

// A notice agentd words itself is read in the reader's language, as on the
// desktop; one it does not know stays as said.
it("says a notice in the reader's language", async () => {
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  const noticed = turn([{ type: "notice", key: "n1", level: "info", text: "Context compacted" }, { type: "notice", key: "n2", level: "warning", text: "Skill budget exceeded." }]);
  await act(async () => root!.render(<Language.Provider value="zh-Hans"><Turn turn={noticed} scope={{} as RecordedScope} readsWholeOutput={false} /></Language.Provider>));
  expect(host.textContent).toContain("上下文已压缩");
  expect(host.textContent).not.toContain("Context compacted");
  expect(host.textContent).toContain("Skill budget exceeded.");
});

// Antigravity's own progress list: a step it tried and could not do has a
// mark of its own, apart from one dropped.
it("marks a plan's failed step apart from a dropped one", async () => {
  await show([{ type: "plan", key: "plan", explanation: "Running the tests", entries: [
    { content: "Read a.txt", status: "completed" },
    { content: "Run the tests", status: "failed" },
    { content: "Ship it", status: "cancelled" },
  ] } as unknown as TurnSegment]);
  expect(host.textContent).toContain("1 of 3 done");
  expect(host.textContent).toContain("Running the tests");
  expect(host.querySelector('path[d^="m21.73 18-8-14"]')).toBeTruthy();
  expect(host.querySelector('path[d="m15 9-6 6"]')).toBeTruthy();
});
