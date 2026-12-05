import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { NAVIGABLE_TURNS, TurnNavigator, turnPreview } from "./TurnNavigator";

const turns = [
  { turnId: "turn-1", prompt: "Explain the repository", assistantText: "It is a desktop workbench.", status: "completed", running: false },
  { turnId: "turn-2", prompt: "Fix the build", assistantText: "The compiler stopped.", status: "failed", running: false },
  { turnId: "turn-3", prompt: "Run the tests", assistantText: "", running: true },
];

describe("TurnNavigator", () => {
  it("bounds whitespace-normalized prompt and response previews", () => {
    expect(turnPreview({ ...turns[0], prompt: `  ${"x".repeat(180)}\n` })).toEqual({
      prompt: `${"x".repeat(139)}…`,
      response: "It is a desktop workbench.",
    });
  });

  it("reads an answer's Markdown as its words", () => {
    const answer = "## Done\n\n- **Checked**: `58848e6` is on [main](https://example.com).\n```sh\nnpm test\n```";
    expect(turnPreview({ ...turns[0], assistantText: answer }).response).toBe("Done Checked: 58848e6 is on main. npm test");
  });

  it("renders accessible turn jumps and the active viewport turn", () => {
    const markup = renderToStaticMarkup(<TurnNavigator activeTurnId="turn-3" onNavigate={() => undefined} turns={turns} />);
    expect(markup).toContain('aria-label="Conversation turns"');
    expect(markup).toContain('aria-label="Jump to turn 1: Explain the repository"');
    expect(markup).toContain('aria-current="step"');
    expect(markup).toContain("Agent is working…");
  });

  it("draws nothing for a conversation of a few turns", () => {
    expect(NAVIGABLE_TURNS).toBe(3);
    expect(renderToStaticMarkup(<TurnNavigator onNavigate={() => undefined} turns={turns.slice(0, NAVIGABLE_TURNS - 1)} />)).toBe("");
  });
});
