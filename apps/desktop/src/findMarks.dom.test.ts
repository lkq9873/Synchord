// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";

import { clearMatches, occurrencePlace, paintMatches, searchedElements, textRanges, turnElement } from "./findMarks";
import type { ConversationOccurrence } from "./generated/ConversationOccurrence";

/** A conversation as ConversationTranscript draws it: each turn's prompt, its answer's text, its steps and thinking. */
function conversation() {
  document.body.innerHTML = `<div class="conversation-scroll">
    <div class="turn-group" data-turn-id="t1">
      <article class="message user-message"><div class="message-body"><div class="message-meta"><strong>You</strong></div><p>Why does the Parser fail?</p></div></article>
      <article class="message agent-message"><div class="message-body"><div class="message-meta"><strong>Claude Code</strong></div>
        <details class="agent-thinking"><summary>Thinking</summary><div class="rich-message"><p>The parser is probably fine.</p></div></details>
        <div class="tool-exploration"><div class="tool-exploration-lead"><div class="rich-message"><p>parser thoughts</p></div></div></div>
        <div class="rich-message"><p>The <strong>par</strong>ser splits on spaces.</p><p>Its end</p><p>parser again</p></div>
      </div></article>
    </div>
    <div class="turn-group" data-turn-id="t2">
      <article class="message user-message"><div class="message-body"><p>Fix the parser</p></div></article>
      <article class="message user-message steered-message"><div class="message-body"><p>and the PARSER tests</p></div></article>
      <article class="message agent-message"><div class="message-body"><div class="rich-message"><p>Done.</p></div></div></article>
    </div>
  </div>`;
  return document.querySelector<HTMLElement>(".conversation-scroll")!;
}

const occurrence = (id: string, turnId: string, speaker: "you" | "agent"): ConversationOccurrence =>
  ({ id, turnId, speaker, seq: 1, snippet: "", offset: 0, length: 6, ranges: [] });

afterEach(() => { document.body.innerHTML = ""; vi.unstubAllGlobals(); });

describe("where the conversation draws what the service searched", () => {
  it("finds the person's words and the answer's, never the thinking or the steps", () => {
    const root = conversation();
    const found = textRanges(searchedElements(root), "parser");
    expect(found.map((range) => range.toString())).toEqual(["Parser", "parser", "parser", "parser", "PARSER"]);
    // Through markup inside a paragraph, but never from one paragraph into the next.
    expect(textRanges(searchedElements(root), "Its endparser")).toHaveLength(0);
    expect(textRanges(searchedElements(root), "end")).toHaveLength(1);
    expect(textRanges(searchedElements(root), "parser", true).map((range) => range.toString())).toEqual(["parser", "parser", "parser"]);
    expect(textRanges(searchedElements(root), "")).toEqual([]);
  });

  it("places an occurrence at its turn, by its ordinal among the same speaker's", () => {
    const root = conversation();
    const occurrences = [occurrence("a", "t1", "you"), occurrence("b", "t1", "agent"), occurrence("c", "t1", "agent"), occurrence("d", "t2", "you"), occurrence("e", "t2", "you")];
    expect(occurrencePlace(root, occurrences, 0, "parser").range?.toString()).toBe("Parser");
    const second = occurrencePlace(root, occurrences, 2, "parser");
    expect(second.turn).toBe(turnElement(root, "t1"));
    expect(second.range?.startContainer.textContent).toBe("parser again");
    // The steered words are the turn's own too.
    expect(occurrencePlace(root, occurrences, 4, "parser").range?.toString()).toBe("PARSER");
    // A turn the conversation has not drawn has no place.
    expect(occurrencePlace(root, [occurrence("z", "t9", "agent")], 0, "parser")).toEqual({});
    // Fewer drawn than found: the last drawn stands in.
    expect(occurrencePlace(root, [...occurrences, occurrence("f", "t2", "you")], 5, "parser").range?.toString()).toBe("PARSER");
  });

  it("marks with the browser's highlights where it has them, and says so where it does not", () => {
    const root = conversation();
    const all = textRanges(searchedElements(root), "parser");
    expect(paintMatches(all, all[0])).toBe(false);
    const registry = new Map<string, { ranges: Range[] }>();
    vi.stubGlobal("CSS", { highlights: registry });
    vi.stubGlobal("Highlight", class { ranges: Range[]; constructor(...ranges: Range[]) { this.ranges = ranges; } });
    expect(paintMatches(all, all[1])).toBe(true);
    expect(registry.get("conversation-find")?.ranges).toHaveLength(5);
    expect(registry.get("conversation-find-current")?.ranges).toEqual([all[1]]);
    paintMatches(all);
    expect(registry.has("conversation-find-current")).toBe(false);
    clearMatches();
    expect(registry.size).toBe(0);
  });
});
