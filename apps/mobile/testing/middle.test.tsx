import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { RenderedTurn, TurnSegment } from "../../desktop/src/sessionHydration";
import type { RecordedScope } from "../src/ui/RecordedMedia";
import { Language } from "../src/ui/strings";
import { RewoundTurns, Turn } from "../src/ui/Thread";
import { WorkspacePath } from "../src/ui/workspacePath";
import { StartChoiceChips, useLaunchOptions } from "../src/ui/StartChoices";
import type { PhoneConnection } from "../../../packages/phone-client/connection";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });

const turn = (extra: Partial<RenderedTurn>) => ({ turnId: "t", prompt: "Do it", attachments: [], steeredPrompts: [], segments: [], assistantText: "", ...extra } as unknown as RenderedTurn);
async function render(node: ReactNode, locale: "en" | "zh-Hans" = "en") {
  host?.remove(); host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value={locale}>{node}</Language.Provider>));
}
const show = (extra: Partial<RenderedTurn>, running = false, locale: "en" | "zh-Hans" = "en") =>
  render(<Turn turn={turn(extra)} scope={{} as RecordedScope} readsWholeOutput={false} running={running} />, locale);
const labels = () => Array.from(host.querySelectorAll("button")).map((button) => button.getAttribute("aria-label"));
const button = (label: string) => [...host.querySelectorAll<HTMLButtonElement>("button")].find((node) => node.getAttribute("aria-label") === label)!;

// The desktop's thought: one grey line of its
// first words, no "thinking process" label; it opens where it stands and
// folds on a tap. The phone still said "思考过程".
it("draws a thought as its first words alone, opening and folding where it stands", async () => {
  const thought: TurnSegment = { type: "thought", key: "th", text: "Check the assumptions.\n\nThen read the tests." };
  await show({ segments: [thought, { type: "text", key: "a", text: "Working on it." }] }, true, "zh-Hans");
  expect(host.textContent).not.toContain("思考过程");
  expect(host.textContent).toContain("Check the assumptions.");
  expect(host.textContent).not.toContain("Then read the tests.");
  // A screen reader still hears what it is.
  expect(labels()).toContain("思考 Check the assumptions.");
  await act(async () => button("思考 Check the assumptions.").click());
  expect(host.querySelector("[role=dialog]")).toBeNull();
  expect(host.textContent).toContain("Then read the tests.");
  await act(async () => button("思考").click());
  expect(host.textContent).not.toContain("Then read the tests.");
});

it("reads Codex's heading-only summaries as plain lines, and says thinking goes on while it has no words", async () => {
  await show({ segments: [{ type: "thought", key: "th", text: "**Checking the build**\n\n**Reading the slow crate**" }] }, true);
  await act(async () => button("Thinking Checking the build").click());
  expect(host.textContent).toContain("Reading the slow crate");
  expect(host.textContent).not.toContain("**");
  await show({ segments: [{ type: "text", key: "a", text: "Looking." }, { type: "thought", key: "th", text: "" }] }, true);
  expect(host.textContent).toContain("Thinking…");
  expect(labels()).toEqual([]);
});

// Antigravity's `@` references a message went with, and what was sent into the turn (305f03b5).
it("shows the @ references a message and a follow-up went with", async () => {
  await show({
    mentions: [{ kind: "conversation", id: "c1", label: "Pairing rework" }],
    segments: [{ type: "text", key: "a", text: "Reading it." },
      { type: "steered", key: "steered:3", prompt: "and the terminal", mentions: [{ kind: "terminal", id: "t1", label: "npm run dev", selectionBytes: 2300 }] }],
  }, true);
  expect(host.textContent).toContain("Pairing rework");
  expect(host.textContent).toContain("Past conversation");
  expect(host.textContent).toContain("npm run dev");
  expect(host.textContent).toContain("3 KiB selected");
  expect(host.textContent).toContain("Follow-up");
});

it("says what began a turn the person did not send, and how a turn ended that did not finish", async () => {
  await show({ prompt: "", origin: { type: "background_task", summary: "cargo test finished" }, segments: [{ type: "text", key: "a", text: "All green." }], assistantText: "All green.", terminalStatus: "completed" });
  expect(host.textContent).toContain("Continued on its own after a background task finished");
  expect(host.textContent).toContain("cargo test finished");
  await show({ segments: [{ type: "text", key: "a", text: "Half." }], assistantText: "Half.", terminalStatus: "cancelled" });
  expect(host.textContent).toContain("Cancelled");
  await show({ segments: [], terminalStatus: "cancelled", interrupted: true });
  expect(host.textContent).toContain("Synchord's service stopped during this turn");
  expect(host.textContent).toContain("No text output");
});

it("names a step's file from the conversation's folder, and a team note stays off the bubble", async () => {
  const read: TurnSegment = { type: "tool", key: "tool:r", tool: { id: "r", title: "/home/me/project/src/socket.ts", kind: "read", status: "completed" } } as unknown as TurnSegment;
  await render(<WorkspacePath.Provider value="/home/me/project"><Turn turn={turn({ prompt: "Fix it\n\n---\nSynchord team: two heads are free", segments: [read] })} scope={{} as RecordedScope} readsWholeOutput={false} running /></WorkspacePath.Provider>);
  expect(labels()).toContain("src/socket.ts · Completed");
  expect(host.textContent).toContain("Fix it");
  expect(host.textContent).not.toContain("Synchord team");
});

// The desktop's `RewoundTurns`: a run of rewound turns is one line that opens.
it("folds rewound turns under one line in the desktop's words", async () => {
  const rewound = [turn({ turnId: "a", prompt: "Delete the old notes", rewound: true }), turn({ turnId: "b", prompt: "And the index", rewound: true })];
  await render(<RewoundTurns turns={rewound} scope={{} as RecordedScope} readsWholeOutput={false} />);
  expect(labels()).toEqual(["2 turns rewound: no longer in the Agent's conversation"]);
  expect(host.textContent).not.toContain("Delete the old notes");
  await act(async () => button("2 turns rewound: no longer in the Agent's conversation").click());
  expect(host.textContent).toContain("Delete the old notes");
  expect(host.textContent).toContain("And the index");
});

// A conversation's start choices, read back as the desktop's title does (e18ec1eb); a desktop that cannot say says nothing.
it("says the start choices a conversation carries, each opening what it is", async () => {
  const options = { toolRestrictions: { allowTools: ["Read", "Grep"], disallowTools: ["mcp__*"] }, appendSystemPrompt: "Answer in one line." };
  const reader = (fails: boolean) => ({ results: () => ({ launchOptions: async () => { if (fails) throw new Error("-32601"); return options; } }) }) as unknown as PhoneConnection;
  function Shown({ client }: { client: PhoneConnection }) { return <StartChoiceChips agent="claude" options={useLaunchOptions(client, "s", true)} />; }
  await render(<Shown client={reader(true)} />);
  expect(labels()).toEqual([]);
  await render(<Shown client={reader(false)} />);
  expect(labels()).toEqual(["Appended prompt", expect.stringMatching(/ tools limited$/)]);
  await act(async () => button("Appended prompt").click());
  expect(host.textContent).toContain("Answer in one line.");
  expect(host.textContent).toContain("Started with these words after the Agent's own system prompt:");
});
