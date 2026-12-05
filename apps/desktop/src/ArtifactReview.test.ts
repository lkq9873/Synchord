import { describe, expect, it } from "vitest";

import { sourceLines, wireComments, type PendingArtifactComment } from "./ArtifactReview";

const SOURCE = "## Goal\n\nAdd remember me.\n\n## Changes\n- `rememberMe` sets the cookie's `maxAge` to 30 days.\n- Tests.\n";

describe("sourceLines", () => {
  it("names the 1-based lines a passage of the source spans", () => {
    const start = SOURCE.indexOf("sets the cookie");
    expect(sourceLines(SOURCE, start, start + "sets the cookie".length)).toEqual({ startLine: 6, endLine: 6 });
    const from = SOURCE.indexOf("Add"), to = SOURCE.indexOf("Tests.") + "Tests.".length;
    expect(sourceLines(SOURCE, from, to)).toEqual({ startLine: 3, endLine: 7 });
    // A passage ending at a line's break stays on that line.
    expect(sourceLines(SOURCE, 0, "## Goal\n".length)).toEqual({ startLine: 1, endLine: 1 });
  });
});

describe("wireComments", () => {
  const comments: PendingArtifactComment[] = [
    { id: "1", artifactName: "plan.md", quote: "sets the cookie", comment: "Make it 14 days.", startLine: 6, endLine: 6 },
    { id: "2", artifactName: "plan.md", quote: "a table's\ncell", comment: "Say why." },
    { id: "3", artifactName: "gone.md", quote: "x", comment: "y" },
  ];
  it("sends a placed passage by its lines and words, and quotes the rest on the whole document", () => {
    const uri = (name: string) => name === "plan.md" ? "file:///brain/c1/plan.md" : undefined;
    expect(wireComments(comments, uri)).toEqual([
      { artifactUri: "file:///brain/c1/plan.md", startLine: 6, endLine: 6, selectedText: "sets the cookie", comment: "Make it 14 days." },
      { artifactUri: "file:///brain/c1/plan.md", comment: "“a table's cell” Say why." },
    ]);
  });
});
