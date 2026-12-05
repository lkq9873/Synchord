// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";
import { TurnTimeline } from "./TurnTimeline";
import type { TurnSegment } from "./sessionHydration";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const bounded: TurnSegment = {
  type: "tool", key: "tool:muse-1",
  tool: { id: "muse-1", title: "seq 300000", status: "completed", kind: "execute",
    detail: { type: "command", command: "seq 300000", output: { text: "line 1\n…\nline 300000\n", omittedBytes: 2_000_000 } } },
};

function show(readsWholeOutput: boolean) {
  return render(
    <LocaleProvider locale="en">
      <TurnTimeline onOpenReference={() => undefined} segments={[bounded]} workspacePath="/w"
        taskControls={{ sessionId: "s", backgroundable: new Set(), readsWholeOutput }} />
    </LocaleProvider>,
  );
}

describe("a tool's whole output", () => {
  it("is read page by page on the reader's word where the Agent keeps it", async () => {
    vi.mocked(callAgentd)
      .mockResolvedValueOnce({ text: "line 1\nline 2\n", nextOffset: 14, end: false })
      .mockResolvedValueOnce({ text: "line 3\n", nextOffset: 21, end: true });
    const { container } = show(true);
    fireEvent.click(container.querySelector("summary")!);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Show the whole output" })); });
    expect(vi.mocked(callAgentd).mock.calls).toEqual([
      ["session.readToolOutput", { sessionId: "s", toolCallId: "muse-1", offset: 0 }],
      ["session.readToolOutput", { sessionId: "s", toolCallId: "muse-1", offset: 14 }],
    ]);
    expect(screen.getByText("Whole output")).toBeTruthy();
    expect(container.textContent).toContain("line 1\nline 2\nline 3\n");
  });

  it("is read for a row that says its whole was kept, without a live conversation", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce({ text: "all of it\n", nextOffset: 10, end: true });
    const kept: TurnSegment = { ...bounded, tool: { ...bounded.tool, id: "claude-1",
      detail: { type: "command", command: "seq 300000", output: { text: "line 1\n…\n", omittedBytes: 2_000_000, outputReadable: true } } } } as TurnSegment;
    const { container } = render(<LocaleProvider locale="en"><TurnTimeline onOpenReference={() => undefined} segments={[kept]} sessionId="closed-1" workspacePath="/w" /></LocaleProvider>);
    fireEvent.click(container.querySelector("summary")!);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Show the whole output" })); });
    expect(vi.mocked(callAgentd).mock.calls).toEqual([["session.readToolOutput", { sessionId: "closed-1", toolCallId: "claude-1", offset: 0 }]]);
    expect(container.textContent).toContain("all of it");
  });

  it("names what a command did in Git, as its Agent reported it", () => {
    const committed: TurnSegment = { ...bounded, tool: { ...bounded.tool, id: "git-1", title: "git commit",
      detail: { type: "command", command: "git commit -m x && gh pr create", output: { text: "done\n" },
        gitOperation: { commit: { sha: "0123456789abcdef0123", kind: "committed", branch: "main" }, push: { branch: "main" },
          pullRequest: { number: 12, url: "https://github.com/o/r/pull/12", action: "created" } } } } } as TurnSegment;
    const { container } = render(<LocaleProvider locale="en"><TurnTimeline onOpenReference={() => undefined} segments={[committed]} workspacePath="/w" /></LocaleProvider>);
    fireEvent.click(container.querySelector("summary")!);
    const note = container.querySelector(".tool-git-operation")!;
    expect(note.textContent).toContain("Committed 0123456789ab on main");
    expect(note.textContent).toContain("Pushed main");
    expect((screen.getByRole("link", { name: "Pull request #12 created" }) as HTMLAnchorElement).href).toBe("https://github.com/o/r/pull/12");
    expect(screen.queryByRole("button", { name: "Show the whole output" })).toBeNull();
  });

  it("is not offered where the Agent keeps no more than the row", () => {
    const { container } = show(false);
    fireEvent.click(container.querySelector("summary")!);
    expect(screen.queryByRole("button", { name: "Show the whole output" })).toBeNull();
  });
});
