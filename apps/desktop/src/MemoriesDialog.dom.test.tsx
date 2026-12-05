// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { MemoriesDialog } from "./MemoriesDialog";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const ON = { enabled: true, useMemories: true, generateMemories: true };

/** Answers each memory method from `answers`, in order of calls. */
function codex(answers: Record<string, unknown[]>) {
  vi.mocked(callAgentd).mockImplementation(async (method: string) => {
    const queue = answers[method];
    if (!queue?.length) throw new Error(`unexpected ${method}`);
    const answer = queue.length > 1 ? queue.shift() : queue[0];
    if (answer instanceof Error) throw answer;
    return answer;
  });
}

function open() {
  const onClose = vi.fn();
  render(<LocaleProvider locale="en"><MemoriesDialog onClose={onClose} sessionId="s" /></LocaleProvider>);
  return onClose;
}

const box = (name: RegExp) => screen.getByRole<HTMLInputElement>("checkbox", { name });

/**
 * Codex's `/memories` switches are defaults every Codex conversation shares
 * (C7). The dialog shows what Codex reads back, never what was asked for, and
 * says when a step did not take.
 */
describe("Codex memories", () => {
  it("reads the switches as shared defaults and changes only the one the user changed", async () => {
    codex({
      "session.memories.read": [{ settings: ON }],
      "session.memories.update": [{ configSaved: true, settings: { ...ON, useMemories: false }, warnings: [] }],
    });
    open();
    await waitFor(() => expect(box(/^Use memories/).checked).toBe(true));
    expect(screen.getByText(/apply to all your Codex conversations/)).toBeTruthy();
    expect(box(/^Create memories/).checked).toBe(true);
    await act(async () => { fireEvent.click(box(/^Use memories/)); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.memories.update", { sessionId: "s", useMemories: false });
    expect(box(/^Use memories/).checked).toBe(false);
    expect(box(/^Create memories/).checked).toBe(true);
  });

  it("says when creating memories was saved but not confirmed for this conversation, and tries that step again", async () => {
    codex({
      "session.memories.read": [{ settings: ON }],
      "session.memories.update": [
        { configSaved: true, settings: { ...ON, generateMemories: false }, currentThreadGenerationApplied: false, warnings: ["Codex did not confirm this conversation."] },
        { configSaved: true, settings: { ...ON, generateMemories: false }, currentThreadGenerationApplied: true, warnings: [] },
      ],
    });
    open();
    await waitFor(() => expect(box(/^Create memories/).checked).toBe(true));
    await act(async () => { fireEvent.click(box(/^Create memories/)); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.memories.update", { sessionId: "s", generateMemories: false });
    expect(screen.getByText(/not confirmed for this conversation/)).toBeTruthy();
    expect(screen.getByText("Codex did not confirm this conversation.")).toBeTruthy();
    // The saved default stays saved: the retry sends the same value again.
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Try again" })); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.memories.update", { sessionId: "s", generateMemories: false });
    expect(screen.queryByText(/not confirmed for this conversation/)).toBeNull();
  });

  it("does not show the requested values when Codex could not read them back", async () => {
    codex({
      "session.memories.read": [{ settings: ON }, { settings: { ...ON, useMemories: false } }],
      "session.memories.update": [{ configSaved: true, warnings: ["Settings could not be read back."] }],
    });
    open();
    await waitFor(() => expect(box(/^Use memories/).checked).toBe(true));
    await act(async () => { fireEvent.click(box(/^Use memories/)); });
    expect(screen.getByText("Saved, but Codex could not read the settings back.", { exact: false })).toBeTruthy();
    expect(screen.queryByRole("checkbox")).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Read again" })); });
    expect(box(/^Use memories/).checked).toBe(false);
  });

  it("turns memories on for new conversations when they are off", async () => {
    codex({
      "session.memories.read": [{ settings: { enabled: false, useMemories: true, generateMemories: true } }],
      "session.memories.enable": [{ configSaved: true, settings: ON, warnings: [] }],
    });
    open();
    await screen.findByText("Memories are off in Codex.");
    expect(screen.getByText("This conversation stays as it is.")).toBeTruthy();
    expect(screen.queryByRole("checkbox")).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Turn on for new conversations" })); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.memories.enable", { sessionId: "s" });
    expect(box(/^Use memories/).checked).toBe(true);
  });

  it("resets all memories only after its own confirmation", async () => {
    codex({ "session.memories.read": [{ settings: ON }], "session.memories.reset": [{ reset: true }] });
    open();
    fireEvent.click(await screen.findByRole("button", { name: "Reset all memories…" }));
    expect(screen.getByRole("heading", { name: "Reset all Codex memories?" })).toBeTruthy();
    expect(screen.getByText(/every conversation and project on this computer/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(callAgentd).not.toHaveBeenCalledWith("session.memories.reset", expect.anything());
    fireEvent.click(screen.getByRole("button", { name: "Reset all memories…" }));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Reset all memories" })); });
    expect(callAgentd).toHaveBeenCalledWith("session.memories.reset", { sessionId: "s", confirm: true });
    expect(screen.getByText("All Codex memories were reset.")).toBeTruthy();
  });

  it("says why nothing could be read, and keeps a refused change from looking made", async () => {
    codex({ "session.memories.read": [new Error("Codex is not running")] });
    open();
    expect(await screen.findByText("Could not read Codex's memory settings: Error: Codex is not running")).toBeTruthy();
    cleanup();
    codex({ "session.memories.read": [{ settings: ON }], "session.memories.update": [new Error("config write refused")] });
    open();
    await waitFor(() => expect(box(/^Use memories/).checked).toBe(true));
    await act(async () => { fireEvent.click(box(/^Use memories/)); });
    expect(screen.getByRole("alert").textContent).toContain("config write refused");
    expect(box(/^Use memories/).checked).toBe(true);
  });
});
