import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ComparisonPanel, comparisonSidesFromOutcomes } from "./ComparisonPanel";
import type { AlignedOutcome } from "./resultAlignment";

describe("comparison panel", () => {
  it("renders independent aligned step statuses without collapsing mixed results", () => {
    const outcomes: AlignedOutcome[] = [
      { key: "1", label: "1. Implement", role: "implement", sessionId: "a", agentName: "Codex", workspacePath: "/a", status: "succeeded", prompt: "do", response: "done" },
      { key: "2", label: "2. Review", role: "review", sessionId: "b", agentName: "Claude Code", workspacePath: "/b", status: "cancelled" },
      { key: "3", label: "3. Revise", role: "revise", sessionId: "a", agentName: "Codex", workspacePath: "/a", status: "pending" },
    ];
    const markup = renderToStaticMarkup(
      <ComparisonPanel
        onClose={() => undefined}
        sides={comparisonSidesFromOutcomes(outcomes)}
        subtitle="Independent statuses · partial success is not collapsed"
        title="Sequential step results"
      />,
    );
    expect(markup).toContain("Sequential step results");
    expect(markup).toContain("succeeded");
    expect(markup).toContain("cancelled");
    expect(markup).toContain("pending");
    expect(markup).toContain("repeat(3, minmax(0, 1fr))");
  });
});
