// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { RewindDialog } from "./RewindDialog";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

function open(canContinue = true) {
  const props = { sessionId: "s", turnId: "t2", message: "Write the notes", canContinue, onClose: vi.fn(), onContinue: vi.fn(async () => undefined) };
  render(<LocaleProvider locale="en"><RewindDialog {...props} /></LocaleProvider>);
  return props;
}

describe("rewind dialog", () => {
  it("shows what a restore changes before anything changes, then restores and continues", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ canRewind: true, filesChanged: ["notes.txt", "src/lib.rs"], insertions: 3, deletions: 1 });
    const props = open();
    expect(screen.getByText("Write the notes")).toBeTruthy();
    await screen.findByText("Restores 2 files to how they were before this message:");
    expect(screen.getByText("notes.txt")).toBeTruthy();
    expect(screen.getByText("+3 −1 lines")).toBeTruthy();
    expect(callAgentd).toHaveBeenCalledWith("session.rewindFiles", { sessionId: "s", turnId: "t2", dryRun: true });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Restore files and continue from here" })); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.rewindFiles", { sessionId: "s", turnId: "t2", dryRun: false });
    expect(props.onContinue).toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalled();
  });

  it("restores the files alone and stays in this conversation", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ canRewind: true, filesChanged: ["notes.txt"], insertions: 1, deletions: 1 });
    const props = open();
    const restore = await screen.findByRole("button", { name: "Restore files" });
    await act(async () => { fireEvent.click(restore); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.rewindFiles", { sessionId: "s", turnId: "t2", dryRun: false });
    expect(props.onContinue).not.toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalled();
  });

  it("names the files changed since the Agent wrote them before overwriting them", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ canRewind: true, filesChanged: ["other.txt", "notes.txt"], changedOutside: ["notes.txt"] });
    const props = open();
    await screen.findByText("Restores 2 files to how they were before this message:");
    const note = screen.getByRole("note");
    expect(note.textContent).toContain("This file was changed after the Agent last wrote it; restoring overwrites those changes:");
    expect(note.textContent).toContain("notes.txt");
    // Grok Build reports no line counts.
    expect(screen.queryByText(/lines$/)).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Restore files" })); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.rewindFiles", { sessionId: "s", turnId: "t2", dryRun: false });
    expect(props.onClose).toHaveBeenCalled();
  });

  // A-010: the checkpoint went away between the preview and the restore.
  it("does not continue after a restore that restored nothing", async () => {
    vi.mocked(callAgentd)
      .mockResolvedValueOnce({ canRewind: true, filesChanged: ["notes.txt"] })
      .mockResolvedValueOnce({ canRewind: false, error: "No file checkpoint found for this message.", filesChanged: [] });
    const props = open();
    const restore = await screen.findByRole("button", { name: "Restore files and continue from here" });
    await act(async () => { fireEvent.click(restore); });
    expect(screen.getByRole("alert").textContent).toContain("No file checkpoint found for this message.");
    expect(props.onContinue).not.toHaveBeenCalled();
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("says which links were left as they were, and continues only when asked", async () => {
    vi.mocked(callAgentd)
      .mockResolvedValueOnce({ canRewind: true, filesChanged: ["notes.txt", "link"] })
      .mockResolvedValueOnce({ canRewind: true, filesChanged: ["notes.txt", "link"], skipped: 1 });
    const props = open();
    const restore = await screen.findByRole("button", { name: "Restore files and continue from here" });
    await act(async () => { fireEvent.click(restore); });
    expect(screen.getByRole("status").textContent).toBe("Restored, except 1 linked file, which the Agent does not restore and left as it was.");
    expect(props.onContinue).not.toHaveBeenCalled();
    // Continuing now does not restore a second time.
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Continue from here" })); });
    expect(vi.mocked(callAgentd).mock.calls.filter(([, params]) => (params as { dryRun: boolean }).dryRun === false)).toHaveLength(1);
    expect(props.onContinue).toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalled();
  });

  it("names the folder a message was sent in when its files can be restored only there", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ canRewind: false, requiredWorkspacePath: "/old", error: "This message was sent in /old. Return to that folder to restore its files.", filesChanged: [] });
    open();
    await screen.findByText("This message was sent in /old. Return to that folder to restore its files.");
    expect(screen.queryByText(/No checkpoint for this message/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Restore files" })).toBeNull();
  });

  it("without a checkpoint it can still continue, and never restores", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ canRewind: false, error: "No file checkpoint found for this message.", filesChanged: [] });
    const props = open();
    await screen.findByText(/No checkpoint for this message/);
    expect(screen.queryByRole("button", { name: "Restore files" })).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Continue from here" })); });
    expect(callAgentd).toHaveBeenCalledTimes(1);
    expect(props.onContinue).toHaveBeenCalled();
  });

  it("the first message cannot continue from before it, and a failed reading is said", async () => {
    vi.mocked(callAgentd).mockRejectedValue(new Error("Wait for the turn to end before restoring files."));
    open(false);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("Wait for the turn to end"));
    expect(screen.queryByRole("button", { name: /continue/i })).toBeNull();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeTruthy();
  });

  it("rewinds the conversation in place after restoring, and gives the message back", async () => {
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.rewindConversation"
      ? { prefill: "Write the notes" }
      : { canRewind: true, filesChanged: ["notes.txt"], insertions: 1, deletions: 1 });
    const onRewound = vi.fn();
    const props = { sessionId: "s", turnId: "t2", message: "Write the notes", canContinue: true, rewindsInPlace: true, onClose: vi.fn(), onContinue: vi.fn(async () => undefined), onRewound };
    render(<LocaleProvider locale="en"><RewindDialog {...props} /></LocaleProvider>);
    expect(screen.getByText(/takes this message and what follows out of the conversation/)).toBeTruthy();
    // A new conversation stays on offer beside rewinding in place.
    expect(await screen.findByRole("button", { name: "Continue in a new conversation" })).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Restore files and rewind" })); });
    expect(vi.mocked(callAgentd).mock.calls.map(([method, params]) => [method, (params as { dryRun?: boolean }).dryRun])).toEqual([
      ["session.rewindFiles", true], ["session.rewindFiles", false], ["session.rewindConversation", undefined],
    ]);
    expect(callAgentd).toHaveBeenLastCalledWith("session.rewindConversation", { sessionId: "s", turnId: "t2" });
    expect(onRewound).toHaveBeenCalledWith("Write the notes");
    expect(props.onContinue).not.toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalled();
  });

  it("restores files only in the rewind itself for an Agent that cannot restore them apart", async () => {
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.rewindConversation"
      ? { prefill: "Write the notes", restoredFiles: ["notes.txt"] }
      : { canRewind: true, filesChanged: ["notes.txt"], insertions: 1, deletions: 1, withConversationOnly: true });
    const onRewound = vi.fn();
    const props = { sessionId: "s", turnId: "t2", message: "Write the notes", canContinue: true, rewindsInPlace: true, onClose: vi.fn(), onContinue: vi.fn(async () => undefined), onRewound };
    render(<LocaleProvider locale="en"><RewindDialog {...props} /></LocaleProvider>);
    expect(await screen.findByText(/only together with rewinding this conversation/)).toBeTruthy();
    // No restoring the files apart, and a new conversation takes none of them back.
    expect(screen.queryByRole("button", { name: "Restore files" })).toBeNull();
    expect(screen.getByRole("button", { name: "Continue in a new conversation" })).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Restore files and rewind" })); });
    expect(vi.mocked(callAgentd).mock.calls.map(([method]) => method)).toEqual(["session.rewindFiles", "session.rewindConversation"]);
    expect(callAgentd).toHaveBeenLastCalledWith("session.rewindConversation", { sessionId: "s", turnId: "t2", restoreFiles: true });
    expect(onRewound).toHaveBeenCalledWith("Write the notes");
  });

  it("leaves the files alone for an Agent that keeps no checkpoints of them", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ prefill: "Write the notes" });
    const onRewound = vi.fn();
    const props = { sessionId: "s", turnId: "t2", message: "Write the notes", canContinue: true, rewindsInPlace: true, keepsFiles: "Codex", onClose: vi.fn(), onContinue: vi.fn(async () => undefined), onRewound };
    render(<LocaleProvider locale="en"><RewindDialog {...props} /></LocaleProvider>);
    expect(screen.getByText("Files stay as they are: Codex keeps no checkpoints of them.")).toBeTruthy();
    expect(screen.queryByText(/No checkpoint for this message/)).toBeNull();
    await act(async () => { fireEvent.click(await screen.findByRole("button", { name: "Rewind to here" })); });
    expect(vi.mocked(callAgentd).mock.calls).toEqual([["session.rewindConversation", { sessionId: "s", turnId: "t2" }]]);
    expect(onRewound).toHaveBeenCalledWith("Write the notes");
    expect(props.onClose).toHaveBeenCalled();
  });

  it("says why the Agent did not rewind, and stays open", async () => {
    vi.mocked(callAgentd).mockImplementation(async (method: string) => {
      if (method === "session.rewindConversation") throw new Error("Claude Code no longer holds that message in its conversation.");
      return { canRewind: true, filesChanged: [] };
    });
    const props = { sessionId: "s", turnId: "t2", message: "Write the notes", canContinue: true, rewindsInPlace: true, onClose: vi.fn(), onContinue: vi.fn(async () => undefined), onRewound: vi.fn() };
    render(<LocaleProvider locale="en"><RewindDialog {...props} /></LocaleProvider>);
    const rewind = await screen.findByRole("button", { name: "Rewind to here" });
    await act(async () => { fireEvent.click(rewind); });
    expect((await screen.findByRole("alert")).textContent).toContain("no longer holds that message");
    expect(props.onRewound).not.toHaveBeenCalled();
    expect(props.onClose).not.toHaveBeenCalled();
  });

  // For an Agent that rewinds in place and keeps file
  // checkpoints (Claude Code, Grok Build) the dialog offers "Restore files",
  // "Restore files and rewind" and "Continue in a new conversation", whose
  // hint says "this one stays as it is". The third restores the files all the
  // same before it forks: what the Agent wrote since, and what the person
  // changed in those files, is overwritten by a button that names no restore.
  it("F2: a button that does not say it restores files does not restore them", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ canRewind: true, filesChanged: ["notes.txt"], insertions: 1, deletions: 1 });
    const props = { sessionId: "s", turnId: "t2", message: "Write the notes", canContinue: true, rewindsInPlace: true, onClose: vi.fn(), onContinue: vi.fn(async () => undefined), onRewound: vi.fn() };
    render(<LocaleProvider locale="en"><RewindDialog {...props} /></LocaleProvider>);
    const button = await screen.findByRole("button", { name: /new conversation/i });
    const saysRestore = /restore/i.test(button.textContent ?? "");
    await act(async () => { fireEvent.click(button); });
    const restored = vi.mocked(callAgentd).mock.calls.some(([method, params]) => method === "session.rewindFiles" && (params as { dryRun?: boolean }).dryRun === false);
    // Either it says so, or it leaves the files alone.
    expect(restored).toBe(saysRestore);
    expect(props.onContinue).toHaveBeenCalled();
  });

  it("says why it could not continue in a new conversation, and stays open", async () => {
    vi.mocked(callAgentd).mockResolvedValue({ canRewind: true, filesChanged: ["notes.txt"], insertions: 1, deletions: 1 });
    const props = { sessionId: "s", turnId: "t2", message: "Write the notes", canContinue: true, rewindsInPlace: true, onClose: vi.fn(),
      onContinue: vi.fn(async () => { throw new Error("That turn is not part of this conversation."); }), onRewound: vi.fn() };
    render(<LocaleProvider locale="en"><RewindDialog {...props} /></LocaleProvider>);
    expect(await screen.findByText("Or continue in a new conversation from before this message; this one and the files stay as they are.")).toBeTruthy();
    await act(async () => { fireEvent.click(await screen.findByRole("button", { name: "Continue in a new conversation" })); });
    expect((await screen.findByRole("alert")).textContent).toContain("not part of this conversation");
    expect(props.onClose).not.toHaveBeenCalled();
    // The files were left as they were.
    expect(vi.mocked(callAgentd).mock.calls.some(([method, params]) => method === "session.rewindFiles" && (params as { dryRun?: boolean }).dryRun === false)).toBe(false);
  });
});
