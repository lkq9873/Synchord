// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { ArtifactRow } from "./ArtifactRow";
import type { ToolDetail } from "./generated/ToolDetail";
import { LocaleProvider } from "./locale";
import type { ToolActivity } from "./sessionHydration";

afterEach(cleanup);
type Artifact = Extract<ToolDetail, { type: "artifact" }>;
const PLAN: Artifact = { type: "artifact", name: "plan.md", summary: "Plan.", path: "/brain/plan.md", content: { text: "## Goal" }, review: true };
const tool = (status: ToolActivity["status"] = "completed") => ({ id: "step-2", title: "Create implementation plan", status, kind: "edit", detail: PLAN } as ToolActivity);

// Antigravity asked them to press Proceed, and there was
// no Proceed. Its own app has one; a reply in words was measured to be taken
// as the approval, so the button is that reply.
it("offers to proceed with a plan that waits for a word, as a reply", () => {
  const onReply = vi.fn();
  render(<LocaleProvider locale="zh-Hans"><ArtifactRow detail={PLAN} onOpenReference={() => undefined} onReply={onReply} tool={tool()} workspacePath="/work" /></LocaleProvider>);
  fireEvent.click(screen.getByRole("button", { name: "按计划执行" }));
  expect(onReply).toHaveBeenCalledWith("Proceed");
});

it("offers nothing where no reply can be sent from it: an earlier turn, or a plan still being written", () => {
  const { rerender } = render(<ArtifactRow detail={PLAN} onOpenReference={() => undefined} tool={tool()} workspacePath="/work" />);
  expect(screen.queryByRole("button", { name: "Proceed" })).toBeNull();
  expect(screen.getByText(/stopped here for your word/)).toBeTruthy();
  rerender(<ArtifactRow detail={PLAN} onOpenReference={() => undefined} onReply={vi.fn()} tool={tool("in_progress")} workspacePath="/work" />);
  expect(screen.queryByRole("button", { name: "Proceed" })).toBeNull();
});

// Antigravity's own probe scripts, kept in its conversation's scratch
// folder, were drawn as documents -- open, their Python set as prose.
it("keeps a script closed, as code, and a working file of the conversation no document", () => {
  const script: Artifact = { type: "artifact", name: "probe3.py", path: "/home/u/.gemini/antigravity-synchord/brain/e1fe/scratch/probe3.py",
    content: { text: "import json\n\n# 1. not a heading\nprint(`x`)\n" }, review: false };
  const { container } = render(<LocaleProvider locale="zh-Hans"><ArtifactRow detail={script} onOpenReference={() => undefined} tool={{ ...tool(), detail: script } as ToolActivity} workspacePath="/work" /></LocaleProvider>);
  const row = container.querySelector("details.artifact") as HTMLDetailsElement;
  expect(row.open).toBe(false);
  expect(screen.getByText("文件")).toBeTruthy();
  // Its text as it is, in a code block: the comment line stays a line, not a list.
  expect(container.querySelector(".artifact-document pre")?.textContent).toContain("# 1. not a heading");
  expect(container.querySelector(".artifact-document ol")).toBeNull();
});

it("still opens a Markdown document for the person as a page", () => {
  const notes: Artifact = { type: "artifact", name: "walkthrough.md", path: "/home/u/.gemini/antigravity-synchord/brain/e1fe/walkthrough.md", content: { text: "## Done" }, review: false };
  const { container } = render(<ArtifactRow detail={notes} onOpenReference={() => undefined} tool={{ ...tool(), detail: notes } as ToolActivity} workspacePath="/work" />);
  expect((container.querySelector("details.artifact") as HTMLDetailsElement).open).toBe(true);
  expect(screen.getByText("Document")).toBeTruthy();
});
