// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DurableSession } from "./generated/DurableSession";
import type { PrepareReviewResponse } from "./generated/PrepareReviewResponse";
import { LocaleProvider } from "./locale";
import { ReviewRequestDialog, type ReviewImplementer } from "./ReviewRequestDialog";

afterEach(cleanup);

const implementer: ReviewImplementer = { sessionId: "work", title: "Parser work", agent: "codex", agentName: "Codex", workspacePath: "/work/one" };
const saved = (sessionId: string, agent: DurableSession["agent"], title: string, workspacePath = "/work/one"): DurableSession => ({
  sessionId, workspaceRoot: "root", workspacePath, agent, agentVersion: "1", transport: "native", title, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 1,
});
const sessions = [saved("work", "codex", "Parser work"), saved("other", "claude", "Standing reviewer", "/work/two")];
const agents = [
  { id: "codex" as const, name: "Codex", models: [{ id: "gpt", name: "GPT" }], efforts: () => ["low", "high"] },
  { id: "claude" as const, name: "Claude Code", models: [{ id: "sonnet", name: "Sonnet" }], efforts: () => [] },
];
const prepared = (tree: string): PrepareReviewResponse => ({
  evidence: {
    revision: { repository: true, branch: "main", head: "0123456789abcdef", tree, workspaceTree: tree },
    base: "0123456789abcdef",
    files: [{ path: "src/lib.rs", status: "M", added: 2, removed: 1 }],
    filesOmitted: 0, diffBytes: 120, diffOmittedBytes: 0,
    checks: [{ command: "cargo test", outcome: "passed", exitCode: 0 }, { command: "npm test", outcome: "failed", exitCode: 1 }],
    turns: 2,
  },
  evidenceText: "---\nSynchord review request · round 1\n",
});

function dialog(overrides: Partial<Parameters<typeof ReviewRequestDialog>[0]> = {}) {
  const props = {
    implementer, agents, sessions, sessionLabel: (session: DurableSession) => session.title, busy: false,
    onClose: vi.fn(), onPrepare: vi.fn(async () => prepared("tree-1")), onRequest: vi.fn(async () => undefined),
    ...overrides,
  };
  return { props, view: render(<ReviewRequestDialog {...props} />) };
}

describe("requesting a cross-Agent review", () => {
  it("shows the evidence before anything is sent, and sends the choice, the brief and the tree shown", async () => {
    const { props } = dialog();
    expect(props.onPrepare).toHaveBeenCalledOnce();
    await waitFor(() => expect(screen.getByText("main at 01234567, with uncommitted work")).toBeTruthy());
    expect(screen.getByText("1 file changed · +2 −1")).toBeTruthy();
    expect(screen.getByText("1 passed · 1 failed")).toBeTruthy();
    expect(screen.getByText("2 turns of this conversation")).toBeTruthy();
    expect(props.onRequest).not.toHaveBeenCalled();
    // Another Agent than the implementer's is the default reviewer.
    expect((screen.getByLabelText("Agent") as HTMLSelectElement).value).toBe("claude");
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "sonnet" } });
    fireEvent.change(screen.getByLabelText("Brief"), { target: { value: "  Check the cancellation path.  " } });
    fireEvent.click(screen.getByRole("button", { name: "Send for review" }));
    await waitFor(() => expect(props.onClose).toHaveBeenCalledOnce());
    expect(props.onRequest).toHaveBeenCalledExactlyOnceWith({ type: "new", agent: "claude", model: "sonnet" }, "Check the cancellation path.", "tree-1");
  });

  it("asks an existing conversation, and says when it cannot read the files", async () => {
    const onRequest = vi.fn(async () => undefined);
    dialog({ initialReviewerId: "other", onRequest });
    await waitFor(() => expect((screen.getByRole("button", { name: "Send for review" }) as HTMLButtonElement).disabled).toBe(false));
    // The implementer itself is not offered.
    expect(screen.queryByRole("option", { name: "Parser work" })).toBeNull();
    expect(screen.getByRole("note").textContent).toContain("another folder");
    fireEvent.click(screen.getByRole("button", { name: "Send for review" }));
    await waitFor(() => expect(onRequest).toHaveBeenCalledOnce());
    expect(onRequest).toHaveBeenCalledWith({ type: "existing", sessionId: "other" }, expect.any(String), "tree-1");
  });

  it("reads the evidence again when the workspace changed after it was shown, and keeps the dialog", async () => {
    let tree = "tree-1";
    const onPrepare = vi.fn(async () => prepared(tree));
    const onRequest = vi.fn(async () => {
      tree = "tree-2";
      throw new Error("remote RPC error -32041: The workspace changed since its evidence was shown.");
    });
    const { props } = dialog({ onPrepare, onRequest });
    await waitFor(() => expect((screen.getByRole("button", { name: "Send for review" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "Send for review" }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("changed since its evidence was read"));
    await waitFor(() => expect(onPrepare).toHaveBeenCalledTimes(2));
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("keeps an edited brief when the request fails, refuses a leading slash, and closes on Escape", async () => {
    const onRequest = vi.fn(async () => { throw new Error("remote RPC error -32021: Wait for this conversation's turn to finish before asking for a review."); });
    const { props } = dialog({ onRequest });
    await waitFor(() => expect((screen.getByRole("button", { name: "Send for review" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.change(screen.getByLabelText("Brief"), { target: { value: "/review" } });
    expect((screen.getByRole("button", { name: "Send for review" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByRole("note").textContent).toContain("slash");
    fireEvent.change(screen.getByLabelText("Brief"), { target: { value: "Keep this scope." } });
    fireEvent.click(screen.getByRole("button", { name: "Send for review" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe("The review was not requested: Wait for this conversation's turn to finish before asking for a review."));
    expect((screen.getByLabelText("Brief") as HTMLTextAreaElement).value).toBe("Keep this scope.");
    fireEvent.keyDown(document, { key: "Escape" });
    expect(props.onClose).toHaveBeenCalledOnce();
  });

  it("asks the same reviewer for another round on what changed since", async () => {
    const onPrepare = vi.fn(async () => {
      const next = prepared("tree-2");
      return { ...next, evidence: { ...next.evidence, sinceRound: 1 } };
    });
    const onRequest = vi.fn(async () => undefined);
    dialog({ nextRound: { round: 2, reviewerTitle: "Review: Parser work", reviewerAgent: "claude" }, onPrepare, onRequest });
    expect(screen.getByRole("heading", { name: "Round 2 of the review" })).toBeTruthy();
    // The reviewer is fixed: no choice to make.
    expect(screen.queryByRole("radio", { name: "New conversation" })).toBeNull();
    expect(screen.getByText("Review: Parser work")).toBeTruthy();
    await waitFor(() => expect(screen.getByText("1 file changed since round 1 · +2 −1")).toBeTruthy());
    expect((screen.getByLabelText("Brief") as HTMLTextAreaElement).value).toContain("earlier findings are addressed");
    fireEvent.click(screen.getByRole("button", { name: "Send for review" }));
    await waitFor(() => expect(onRequest).toHaveBeenCalledOnce());
    expect(onRequest).toHaveBeenCalledWith(undefined, expect.stringContaining("earlier findings"), "tree-2");
  });

  it("speaks the reader's language", async () => {
    render(<LocaleProvider locale="zh-Hans"><ReviewRequestDialog agents={agents} busy implementer={implementer} onClose={vi.fn()} onPrepare={async () => prepared("t")} onRequest={vi.fn()} sessionLabel={(session) => session.title} sessions={sessions} /></LocaleProvider>);
    await waitFor(() => expect(screen.getByText("main，提交 01234567，含未提交的改动")).toBeTruthy());
    expect(screen.getByText("1 项通过 · 1 项失败")).toBeTruthy();
    // The implementer is busy: nothing can be sent yet.
    expect((screen.getByRole("button", { name: "发送审查" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
