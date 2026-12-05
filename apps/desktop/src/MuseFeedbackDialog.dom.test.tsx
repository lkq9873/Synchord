// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import type { MuseFeedbackPreview } from "./generated/MuseFeedbackPreview";
import type { MuseFeedbackResult } from "./generated/MuseFeedbackResult";
import { LocaleProvider } from "./locale";
import { MuseFeedbackDialog } from "./MuseFeedbackDialog";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

/** The service's preview: the fields as given, and the request whole. */
function previewOf(params: Record<string, unknown>): MuseFeedbackPreview {
  return { sessionId: String(params.sessionId), classification: params.classification as MuseFeedbackPreview["classification"], note: String(params.note),
    withFiles: Boolean(params.withFiles), attachSessionRecord: Boolean(params.attachSessionRecord),
    payload: JSON.stringify({ commandId: "c1", sessionId: "native-1", classification: params.classification, note: params.note, withFiles: params.withFiles, attachSessionRecord: params.attachSessionRecord }, null, 2),
    explanation: "This is everything Synchord will send, shown whole." };
}
function answering(receipt: Partial<MuseFeedbackResult> = {}) {
  vi.mocked(callAgentd).mockImplementation(async (method: string, params?: unknown) => {
    if (method === "session.museFeedback.preview") return previewOf(params as Record<string, unknown>);
    if (method === "session.museFeedback.submit") return { sessionId: "m1", outcome: "uploaded", bundlePath: "/home/u/.local/share/muse/feedback/b1", sessionRecordAttached: false, sessionRecordTruncated: false, ...receipt };
    throw new Error(method);
  });
}
const view = (note = "") => render(<LocaleProvider locale="en"><MuseFeedbackDialog initialNote={note} onClose={vi.fn()} sessionId="m1" /></LocaleProvider>);
const button = (name: string | RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;
const box = (name: RegExp) => screen.getByRole("checkbox", { name }) as HTMLInputElement;

it("previews everything that goes, whole, and sends exactly what was previewed", async () => {
  answering({ sessionRecordAttached: true });
  const long = `The diff view froze. ${"x".repeat(6000)} end of the note`;
  view(long);
  // Nothing to preview until it says what it is about.
  expect(button("Preview").disabled).toBe(true);
  fireEvent.click(screen.getByRole("radio", { name: "Something is broken" }));
  // The record waits for the environment, which is not files of the workspace.
  expect(box(/This conversation's record/).disabled).toBe(true);
  expect(screen.getByText(/No files of the workspace/)).toBeTruthy();
  fireEvent.click(box(/Environment details and recent activity/));
  fireEvent.click(box(/This conversation's record/));
  await act(async () => { fireEvent.click(button("Preview")); });
  expect(callAgentd).toHaveBeenCalledWith("session.museFeedback.preview", { sessionId: "m1", classification: "bug", note: long, withFiles: true, attachSessionRecord: true });
  // Whole, never shortened: the note and the request.
  expect(screen.getAllByText((content) => content.includes("end of the note")).length).toBeGreaterThanOrEqual(2);
  expect(screen.getByText(/"commandId": "c1"/)).toBeTruthy();
  await act(async () => { fireEvent.click(button("Send to Muse Code")); });
  expect(callAgentd).toHaveBeenLastCalledWith("session.museFeedback.submit", { sessionId: "m1", classification: "bug", note: long, withFiles: true, attachSessionRecord: true, confirmed: true });
  const receipt = screen.getByRole("status");
  expect(receipt.textContent).toContain("Sent: Muse Code uploaded it.");
  expect(receipt.textContent).toContain("/home/u/.local/share/muse/feedback/b1");
  expect(receipt.textContent).toContain("A copy of the record stays in Muse Code's data folder.");
});

it("asks a report of something broken for its words, and keeps the record to a bug or a bad result", () => {
  answering();
  view();
  fireEvent.click(screen.getByRole("radio", { name: "Something is broken" }));
  expect(screen.getByRole("note").textContent).toBe("Say what went wrong: a report of something broken needs a few words.");
  expect(button("Preview").disabled).toBe(true);
  fireEvent.click(box(/Environment details/));
  fireEvent.click(screen.getByRole("radio", { name: "A good result" }));
  expect(button("Preview").disabled).toBe(false);
  expect(box(/This conversation's record/).disabled).toBe(true);
  expect(screen.getByText("Only with the environment details, about something broken or a bad result.")).toBeTruthy();
});

it("previews again what was changed after a preview, and sends that", async () => {
  answering();
  view("First words");
  fireEvent.click(screen.getByRole("radio", { name: "A bad result" }));
  await act(async () => { fireEvent.click(button("Preview")); });
  fireEvent.click(button("Back"));
  // Back to the form as it was, Send gone until it is previewed again.
  expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("First words");
  expect(screen.queryByRole("button", { name: "Send to Muse Code" })).toBeNull();
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "Second words" } });
  await act(async () => { fireEvent.click(button("Preview")); });
  await act(async () => { fireEvent.click(button("Send to Muse Code")); });
  expect(callAgentd).toHaveBeenLastCalledWith("session.museFeedback.submit", expect.objectContaining({ note: "Second words", confirmed: true }));
});

it("says it was not sent where Muse Code did not send it, and Muse's own word where it is new", async () => {
  answering({ outcome: "noCredential" });
  view();
  fireEvent.click(screen.getByRole("radio", { name: "Something else" }));
  await act(async () => { fireEvent.click(button("Preview")); });
  await act(async () => { fireEvent.click(button("Send to Muse Code")); });
  expect(screen.getByRole("status").textContent).toContain("Not sent: Muse Code is not signed in.");
  cleanup();
  answering({ outcome: "dark" });
  view();
  fireEvent.click(screen.getByRole("radio", { name: "Something else" }));
  await act(async () => { fireEvent.click(button("Preview")); });
  await act(async () => { fireEvent.click(button("Send to Muse Code")); });
  expect(screen.getByRole("status").textContent).toContain("Muse Code answered: dark");
  expect(screen.getByRole("status").textContent).not.toContain("Sent:");
});

it("says a refusal in the reader's language, and stays on the preview to try again", async () => {
  vi.mocked(callAgentd).mockImplementation(async (method: string, params?: unknown) => {
    if (method === "session.museFeedback.preview") return previewOf(params as Record<string, unknown>);
    throw new Error("Muse Code did not take the feedback: feedback/submit requires the feedback capability");
  });
  render(<LocaleProvider locale="zh-Hans"><MuseFeedbackDialog onClose={vi.fn()} sessionId="m1" /></LocaleProvider>);
  fireEvent.click(screen.getByRole("radio", { name: "其他" }));
  await act(async () => { fireEvent.click(button("预览")); });
  await act(async () => { fireEvent.click(button("发给 Muse Code")); });
  expect(screen.getByRole("alert").textContent).toBe("未发送：Muse Code 没有接收这份反馈：feedback/submit requires the feedback capability");
  expect(button("发给 Muse Code")).toBeTruthy();
});
