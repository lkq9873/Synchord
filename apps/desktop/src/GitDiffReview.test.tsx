import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { GitDiffReview } from "./GitDiffReview";

describe("GitDiffReview", () => {
  it("keeps staged and working-tree hunks distinct", () => {
    const markup = renderToStaticMarkup(
      <GitDiffReview
        diff={{
          path: "review.txt",
          revision: "review-1",
          patch: "@@ -1 +1 @@\n-old\n+new\n",
          truncated: false,
          hunks: [
            { id: "staged-1", layer: "staged", header: "@@ -1 +1 @@", patch: "@@ -1 +1 @@\n-old\n+new\n" },
            { id: "working-1", layer: "unstaged", header: "@@ -3 +3 @@", patch: "@@ -3 +3 @@\n-before\n+after\n" },
          ],
        }}
        onError={() => undefined}
        onMutated={() => undefined}
        sessionId="session-1"
      />,
    );
    expect(markup).toContain("Staged hunk");
    expect(markup).toContain("Working tree hunk");
    expect(markup).toContain("Review stage");
    expect(markup).toContain("Review unstage");
  });
});
