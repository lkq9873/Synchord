// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import type { GrokFeedbackPreview } from "./generated/GrokFeedbackPreview";
import { GrokFeedbackDialog } from "./GrokFeedbackDialog";
import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const EXPLANATION = "This is everything Synchord sends, shown whole. Grok Build adds this conversation's id, its model, Grok Build's version, this conversation's folder path and its context-window counts, keeps a copy in the conversation's feedback.jsonl on this computer, and sends the report to xAI. Synchord does not ask it to upload this conversation's trace or files.";

/** The service's preview: the text as given and Grok's call whole. */
function previewOf(params: Record<string, unknown>): GrokFeedbackPreview {
  return { sessionId: String(params.sessionId), text: String(params.text),
    payload: JSON.stringify({ session_id: "native-1", feedback_text: params.text }, null, 2), explanation: EXPLANATION };
}
function answering(outcome = "submitted") {
  vi.mocked(callAgentd).mockImplementation(async (method: string, params?: unknown) => {
    if (method === "session.grokFeedback.preview") return previewOf(params as Record<string, unknown>);
    if (method === "session.grokFeedback.submit") return { sessionId: "g1", outcome };
    throw new Error(method);
  });
}
const view = (initialText = "", locale: "en" | "zh-Hans" = "en") =>
  render(<LocaleProvider locale={locale}><GrokFeedbackDialog initialText={initialText} onClose={vi.fn()} sessionId="g1" /></LocaleProvider>);
const button = (name: string | RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;

it("previews everything that goes, whole, and sends exactly what was previewed", async () => {
  answering();
  const long = `The diff view froze. ${"x".repeat(6000)} end of the words`;
  view(long);
  await act(async () => { fireEvent.click(button("Preview")); });
  expect(callAgentd).toHaveBeenCalledWith("session.grokFeedback.preview", { sessionId: "g1", text: long });
  // Whole, never shortened: the words and Grok's call; and what Grok Build adds to it.
  expect(screen.getAllByText((content) => content.includes("end of the words")).length).toBeGreaterThanOrEqual(2);
  expect(screen.getByText(/"session_id": "native-1"/)).toBeTruthy();
  expect(screen.getByText(/this conversation's folder path/)).toBeTruthy();
  await act(async () => { fireEvent.click(button("Send to Grok Build")); });
  expect(callAgentd).toHaveBeenLastCalledWith("session.grokFeedback.submit", { sessionId: "g1", text: long, confirmed: true });
  expect(screen.getByRole("status").textContent).toContain("Sent: Grok Build sent it to xAI.");
});

it("sends nothing without words, and says when Grok kept it on this computer only", async () => {
  answering("local_only");
  view();
  expect(button("Preview").disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "   " } });
  expect(button("Preview").disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "Thanks" } });
  await act(async () => { fireEvent.click(button("Preview")); });
  await act(async () => { fireEvent.click(button("Send to Grok Build")); });
  expect(screen.getByRole("status").textContent).toContain("Not sent: Grok Build kept it on this computer only.");
});

it("says Grok's refusal and what Grok Build adds in the reader's language", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method: string, params?: unknown) => {
    if (method === "session.grokFeedback.preview") return previewOf(params as Record<string, unknown>);
    throw new Error("Grok Build did not take the feedback: Feedback is off: [features] feedback is set to false by the GROK_FEEDBACK_ENABLED environment variable.");
  });
  view("界面卡住了", "zh-Hans");
  await act(async () => { fireEvent.click(button("预览")); });
  expect(screen.getByText(/对话所在文件夹路径/)).toBeTruthy();
  await act(async () => { fireEvent.click(button("发送给 Grok Build")); });
  expect(screen.getByRole("alert").textContent).toContain("Grok Build 没有接收这份反馈：Feedback is off");
});
