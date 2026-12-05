// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call }));
import { DiffContent } from "./DiffContent";
import { FeedbackContext, useFeedback, type Feedback } from "./feedback";
import { AnswerPassage, FeedbackTray } from "./FeedbackUi";
import { GitDiffReview, hunkSideLines } from "./GitDiffReview";
import { RichMessage } from "./RichMessage";

beforeEach(() => { vi.clearAllMocks(); });
afterEach(cleanup);

const PATCH = "@@ -10,3 +10,4 @@\n const a = 1;\n-const b = 2;\n+const b = 3;\n+const c = 4;\n return a;\n";

function Harness({ children }: { children: (feedback: Feedback) => React.ReactNode }) {
  const feedback = useFeedback("s1", true);
  return <FeedbackContext.Provider value={feedback}>{children(feedback)}</FeedbackContext.Provider>;
}

// Comments on a passage of an answer and on a diff's lines, kept by the
// service as drafts until sent together.
it("adds a comment on chosen words of an ended answer, naming its chunks", async () => {
  let drafts: unknown[] = [];
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "session.feedback.list") return { revision: 1, drafts };
    if (method === "session.feedback.add") { drafts = [{ id: "d1", target: params.target, selectedText: params.selectedText, comment: params.comment }]; return { revision: 2, drafts }; }
    throw new Error(method);
  });
  const source = "The pool was full.\n\nRetries reuse it.";
  render(<Harness>{() => <AnswerPassage chunks={[{ seq: 5, length: 10 }, { seq: 6, length: source.length - 10 }]} source={source} turnId="t1">
    <RichMessage onOpenReference={() => undefined} sourcePositions workspacePath="/w">{source}</RichMessage>
  </AnswerPassage>}</Harness>);
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.feedback.list", { sessionId: "s1" }));
  const paragraph = screen.getByText("The pool was full.");
  expect(paragraph.getAttribute("data-src-start")).toBe("0");
  const range = document.createRange();
  range.setStart(paragraph.firstChild!, 4); range.setEnd(paragraph.firstChild!, 8);
  window.getSelection()!.removeAllRanges(); window.getSelection()!.addRange(range);
  fireEvent.mouseUp(paragraph);
  fireEvent.click(await screen.findByRole("button", { name: "Comment" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Comment" }), { target: { value: "Is there a log?" } });
  fireEvent.click(screen.getByRole("button", { name: "Add comment" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.feedback.add", {
    sessionId: "s1", revision: 1, target: { type: "answer", turn_id: "t1", ranges: [{ seq: 5, offset: 4, length: 4 }] }, selectedText: "pool", comment: "Is there a log?",
  }));
});

it("comments on two lines of a hunk on its new side, quoting them as they are", async () => {
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "session.feedback.list"
    ? { revision: 4, drafts: [] } : { revision: 5, drafts: [{ id: "d1", target: params.target, selectedText: params.selectedText, comment: params.comment }] });
  render(<Harness>{(feedback) => <GitDiffReview diff={{ repository: "/w", path: "src/a.ts", revision: "r9", patch: PATCH, truncated: false, hunks: [{ id: "h1", layer: "unstaged", header: "@@ -10,3 +10,4 @@", patch: PATCH }] }}
    feedback={feedback} onError={() => undefined} onMutated={() => undefined} sessionId="s1" />}</Harness>);
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.feedback.list", { sessionId: "s1" }));
  const picks = screen.getAllByRole("button", { name: "Comment on this line" });
  // Lines: 10 (both), 11 old, 11 new, 12 new, 12/13 (both).
  fireEvent.click(picks[2]);
  fireEvent.click(picks[3], { shiftKey: true });
  expect(screen.getByText(/src\/a\.ts:11-12/)).toBeTruthy();
  fireEvent.change(screen.getByRole("textbox", { name: "Comment" }), { target: { value: "Why 3?" } });
  fireEvent.click(screen.getByRole("button", { name: "Add comment" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.feedback.add", {
    sessionId: "s1", revision: 4, target: { type: "diff", repository: "/w", path: "src/a.ts", revision: "r9", layer: "unstaged", side: "new", start_line: 11, end_line: 12 },
    selectedText: "const b = 3;\nconst c = 4;", comment: "Why 3?",
  }));
});

it("reads a hunk's lines on each side without their prefixes", () => {
  expect([...hunkSideLines(PATCH, "new")]).toEqual([[10, "const a = 1;"], [11, "const b = 3;"], [12, "const c = 4;"], [13, "return a;"]]);
  expect([...hunkSideLines(PATCH, "old")]).toEqual([[10, "const a = 1;"], [11, "const b = 2;"], [12, "return a;"]]);
});

it("shows the drafts, sends them as one turn with a note, and says a stale panel reloaded", async () => {
  let revision = 7;
  const draft = { id: "d1", target: { type: "diff", repository: "/w", path: "src/a.ts", revision: "r9", layer: "unstaged", side: "new", start_line: 11, end_line: 12 }, selectedText: "const b = 3;", comment: "Why 3?" };
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => {
    if (method === "session.feedback.list") return { revision, drafts: revision > 8 ? [] : [draft] };
    if (method === "session.feedback.remove") { revision = 8; throw Object.assign(new Error("feedback revision changed"), { code: -32043 }); }
    if (method === "session.feedback.send") { revision = 9; return { revision, drafts: [], lastSend: { id: "x", draftRevision: 8, status: "sent", turnId: "t9" } }; }
    void params;
    throw new Error(method);
  });
  render(<Harness>{(feedback) => <FeedbackTray feedback={feedback} />}</Harness>);
  fireEvent.click(await screen.findByRole("button", { name: /1 comment/ }));
  expect(screen.getByText("src/a.ts:11-12")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Remove this comment" }));
  await screen.findByText("They changed elsewhere and were read again.");
  fireEvent.change(screen.getByRole("textbox", { name: "A note to send with them (optional)" }), { target: { value: "Please fix both." } });
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Send it" })); });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.feedback.send", { sessionId: "s1", revision: 8, prompt: "Please fix both." }));
  await waitFor(() => expect(screen.queryByRole("button", { name: /comment/ })).toBeNull());
});

it("marks the chosen lines and offers each numbered line, no meta line", () => {
  render(<DiffContent onPickLine={() => undefined} patch={PATCH} pickLabel="Pick" picked={{ side: "new", start: 11, end: 12 }} />);
  expect(screen.getAllByRole("button", { name: "Pick" })).toHaveLength(5);
  expect(document.querySelectorAll(".diff-line.is-picked")).toHaveLength(2);
});
