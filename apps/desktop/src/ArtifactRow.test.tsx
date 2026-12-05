import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ArtifactRow } from "./ArtifactRow";
import type { ToolDetail } from "./generated/ToolDetail";
import { LocaleProvider } from "./locale";
import type { ToolActivity } from "./sessionHydration";

type Artifact = Extract<ToolDetail, { type: "artifact" }>;

const PLAN: Artifact = {
  type: "artifact",
  name: "create_notes_plan.md",
  summary: "Plan to create notes.txt.",
  path: "/home/me/.gemini/antigravity-synchord/brain/7b96/create_notes_plan.md",
  content: { text: "## Goal\n\nCreate `notes.txt`.\n\n- [ ] Write the file\n" },
  review: true,
};

function row(detail: Artifact, status: ToolActivity["status"] = "completed", locale: "en" | "zh-Hans" = "en"): string {
  const tool = { id: "antigravity-7b96-step-2", title: "Create implementation plan", status, kind: "edit", detail } as ToolActivity;
  return renderToStaticMarkup(<LocaleProvider locale={locale}><ArtifactRow detail={detail} onOpenReference={() => undefined} tool={tool} workspacePath="/work" /></LocaleProvider>);
}

// Asked Antigravity for a plan on the installed 1.9.0
// and was shown a file change at a path under ~/.gemini, with nothing to read.
describe("a document the Agent wrote for the reader", () => {
  it("is shown open, as the document, and says the Agent waits for a word on it", () => {
    const html = row(PLAN);
    expect(html).toContain("<details");
    expect(html).toContain("open=\"\"");
    expect(html).toContain("For your review");
    expect(html).toContain("create_notes_plan.md");
    expect(html).toContain("Plan to create notes.txt.");
    // Markdown, not its source.
    expect(html).toMatch(/<h2[^>]*>Goal<\/h2>/);
    expect(html).not.toContain("## Goal");
    expect(html).toContain("The Agent has stopped here for your word on this.");
    expect(row(PLAN, "completed", "zh-Hans")).toContain("待你审阅");
  });

  it("is only a document when no word on it was asked for", () => {
    const html = row({ ...PLAN, name: "walkthrough.md", review: false });
    expect(html).toContain(">Document<");
    expect(html).not.toContain("For your review");
    expect(html).not.toContain("stopped here");
  });

  it("says what it cannot show: one still being written, one unread, one cut", () => {
    const writing = row({ ...PLAN, content: undefined }, "in_progress");
    expect(writing).toContain("Writing document…");
    expect(writing).not.toContain("stopped here");
    expect(writing).not.toContain("could not be read");
    expect(row({ ...PLAN, content: undefined })).toContain("The document could not be read.");
    expect(row({ ...PLAN, content: { text: "## Goal", omittedBytes: 12 } })).toContain("longer than is shown here");
    expect(row(PLAN, "failed")).toContain("Document not written");
  });
});
