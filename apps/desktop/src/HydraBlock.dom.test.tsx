// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TeamHead } from "./generated/TeamHead";
import { TeamBlocksContext, TurnIdContext, type TeamBlocks } from "./HydraBlock";
import { RichMessage } from "./RichMessage";

afterEach(cleanup);

const BLOCK = "Splitting the work.\n\n```hydra\n[{\"member\": \"codex-1\", \"title\": \"Parser\", \"brief\": \"Fix the parser.\"},\n {\"member\": \"codex-2\", \"title\": \"Docs\", \"brief\": \"Write the docs.\"}]\n```";

function head(sessionId: string, title: string, member: string, status: TeamHead["status"], leadTurnId = "t1"): TeamHead {
  return { handle: `h${sessionId}`, sessionId, agent: "codex", title, member, status, startedAtUnixMs: Number(sessionId), live: status === "running", leadTurnId };
}

function show(markdown: string, blocks?: TeamBlocks, turnId = "t1") {
  return render(<TeamBlocksContext.Provider value={blocks}>
    <TurnIdContext.Provider value={turnId}>
      <RichMessage onOpenReference={() => undefined} workspacePath="/w">{markdown}</RichMessage>
    </TurnIdContext.Provider>
  </TeamBlocksContext.Provider>);
}

describe("a lead's hydra block", () => {
  it("lists each part with the member that took it and its state, and opens the member", () => {
    const onOpen = vi.fn();
    show(BLOCK, { heads: [head("1", "Parser", "codex-1", "running"), head("9", "Other", "codex-2", "completed", "t0")], onOpen });
    const parts = screen.getAllByRole("listitem");
    expect(parts).toHaveLength(2);
    expect(within(parts[0]).getByText("Parser")).toBeTruthy();
    expect(within(parts[0]).getByText("codex-1 · Running")).toBeTruthy();
    fireEvent.click(within(parts[0]).getByRole("button", { name: "Open" }));
    expect(onOpen).toHaveBeenCalledWith("1");
    // Not started (yet): no state, nothing to open; another turn's member is not its.
    expect(within(parts[1]).getByText("codex-2")).toBeTruthy();
    expect(within(parts[1]).queryByRole("button")).toBeNull();
    // The task folded, and the block as written.
    expect(within(parts[1]).getByText("Write the docs.")).toBeTruthy();
    expect(screen.getByText("As written")).toBeTruthy();
    expect(screen.getByText("Parts for members")).toBeTruthy();
  });

  it("says a part is being written while its turn runs, and cut off once it ended", () => {
    const writing = "```hydra\n[{\"member\": \"codex-1\", \"title\": \"Parser\", \"brief\": \"Fix.\"},\n {\"member\": \"codex-2\", \"ti";
    show(writing, { heads: [], activeTurnId: "t1" });
    expect(screen.getAllByRole("listitem").map((item) => item.textContent)).toContain("Writing the next part…");
    cleanup();
    show(writing, { heads: [] });
    expect(screen.getByText("A part was cut off before it was whole.")).toBeTruthy();
  });

  it("shows a block that holds no parts as it is", () => {
    show("```hydra\nnot json\n```");
    expect(screen.queryByText("Parts for members")).toBeNull();
    expect(screen.getByText("not json")).toBeTruthy();
  });
});
