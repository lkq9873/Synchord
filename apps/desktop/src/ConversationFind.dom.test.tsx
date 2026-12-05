// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const rpc = vi.hoisted(() => ({ callAgentd: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: rpc.callAgentd }));

import { ConversationFind, earlyHit } from "./ConversationFind";
import type { ConversationOccurrence } from "./generated/ConversationOccurrence";
import { LocaleProvider } from "./locale";

const hit = (id: string, turnId: string, speaker: "you" | "agent" = "agent", seq = 2): ConversationOccurrence =>
  ({ id, turnId, speaker, seq, snippet: "", offset: 0, length: 6, ranges: [{ seq, offset: 4, length: 6 }] });

let scrolled: Element[];
let painted: Map<string, { ranges: Range[] }>;

beforeEach(() => {
  scrolled = [];
  Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this); };
  painted = new Map();
  vi.stubGlobal("CSS", { highlights: painted });
  vi.stubGlobal("Highlight", class { ranges: Range[]; constructor(...ranges: Range[]) { this.ranges = ranges; } });
});
afterEach(() => { cleanup(); rpc.callAgentd.mockReset(); vi.unstubAllGlobals(); });

function view(onClose = vi.fn()) {
  const root = createRef<HTMLDivElement>();
  const utils = render(<LocaleProvider locale="en">
    <div className="conversation-scroll" ref={root}>
      {["t1", "t2", "t3"].map((turn) => <div className="turn-group" data-turn-id={turn} key={turn}>
        <article className="message agent-message"><div className="message-body"><div className="rich-message"><p>The parser in {turn}.</p></div></div></article>
      </div>)}
    </div>
    <ConversationFind drawn={0} focusRequest={1} onClose={onClose} root={root} sessionId="s1" />
  </LocaleProvider>);
  return { ...utils, onClose, field: screen.getByRole("textbox", { name: "Find in this conversation" }) };
}

describe("finding in the conversation", () => {
  it("finds in the whole record, steps through it a page at a time, and marks where it is", async () => {
    rpc.callAgentd.mockImplementation(async (method: string, params: { cursor?: string }) => {
      if (method !== "session.searchOccurrences") throw new Error(method);
      return params.cursor ? { occurrences: [hit("c", "t3")], revision: "r", searchedThroughSeq: 9, compactedPrefixOmitted: false }
        : { occurrences: [hit("a", "t1"), hit("b", "t2")], nextCursor: "next", revision: "r", searchedThroughSeq: 9, compactedPrefixOmitted: false };
    });
    const { field } = view();
    expect(document.activeElement).toBe(field);
    fireEvent.change(field, { target: { value: " parser " } });
    expect(await screen.findByText("1 / 2+")).toBeTruthy();
    expect(rpc.callAgentd).toHaveBeenCalledWith("session.searchOccurrences", { sessionId: "s1", query: "parser", limit: 50 });
    // Every drawn match is marked; the current one is the first turn's. The
    // marks follow the count by an effect, which a loaded machine can let
    // the count's render overtake.
    await waitFor(() => expect(painted.get("conversation-find")?.ranges).toHaveLength(3));
    expect(painted.get("conversation-find-current")?.ranges[0].startContainer.textContent).toBe("The parser in ");
    await waitFor(() => expect(scrolled.at(-1)?.closest("[data-turn-id]")?.getAttribute("data-turn-id")).toBe("t1"));

    fireEvent.keyDown(field, { key: "Enter" });
    expect(await screen.findByText("2 / 2+")).toBeTruthy();
    // Past the last found: the next page, and on to its first.
    fireEvent.keyDown(field, { key: "Enter" });
    expect(await screen.findByText("3 / 3")).toBeTruthy();
    expect(rpc.callAgentd).toHaveBeenLastCalledWith("session.searchOccurrences", { sessionId: "s1", query: "parser", limit: 50, cursor: "next" });
    await waitFor(() => expect(scrolled.at(-1)?.closest("[data-turn-id]")?.getAttribute("data-turn-id")).toBe("t3"));
    // The end comes round to the start, and back again.
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(await screen.findByText("1 / 3")).toBeTruthy();
    fireEvent.keyDown(field, { key: "Enter", shiftKey: true });
    expect(await screen.findByText("3 / 3")).toBeTruthy();
  });

  it("says when nothing is found, and starts a query again when the conversation changed under it", async () => {
    let calls = 0;
    rpc.callAgentd.mockImplementation(async () => {
      calls += 1;
      if (calls === 1) throw new Error("remote RPC error -32025: both search workers are busy");
      if (calls === 2) throw new Error("remote RPC error -32024: the conversation changed; search again");
      return { occurrences: [], revision: "r2", searchedThroughSeq: 3, compactedPrefixOmitted: false };
    });
    const { field } = view();
    fireEvent.change(field, { target: { value: "nothing" } });
    expect(await screen.findByText("No matches", {}, { timeout: 3000 })).toBeTruthy();
    expect(calls).toBe(3);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("button", { name: "Next" })).toHaveProperty("disabled", true);
  });

  it("shows the service's refusal rather than no matches", async () => {
    rpc.callAgentd.mockRejectedValue(new Error("remote RPC error -32021: stored data is unavailable"));
    const { field } = view();
    fireEvent.change(field, { target: { value: "parser" } });
    expect((await screen.findByRole("alert")).textContent).toBe("stored data is unavailable");
    expect(screen.queryByText("No matches")).toBeNull();
  });

  it("reads a hit the conversation has not drawn from its window of the record", async () => {
    rpc.callAgentd.mockImplementation(async (method: string) => method === "session.searchOccurrences"
      ? { occurrences: [hit("old", "t0")], revision: "r", searchedThroughSeq: 9, compactedPrefixOmitted: true }
      : { events: [{ sessionId: "s1", seq: 2, turnId: "t0", event: { type: "agent_message_chunk", text: "Old parser notes" } }],
        turnStart: { sessionId: "s1", seq: 1, turnId: "t0", event: { type: "turn_started", prompt: "What about the\nparser?", attachments: [] } },
        targetSeq: 2, windowAfterSeq: 2, nextAfterSeq: 2, hasMoreBefore: true, hasMoreAfter: false, compactedPrefixOmitted: true, revision: "r", searchedThroughSeq: 9 });
    const { field } = view();
    fireEvent.change(field, { target: { value: "parser" } });
    const note = await screen.findByRole("note");
    expect(rpc.callAgentd).toHaveBeenCalledWith("session.readSearchWindow", { sessionId: "s1", occurrenceId: "old", beforeEvents: 0, afterEvents: 0 });
    expect(note.textContent).toContain("earlier history the conversation has not drawn");
    expect(note.textContent).toContain("You What about the parser?");
    expect(note.querySelector("mark")?.textContent).toBe("parser");
    expect(scrolled).toEqual([]);
  });

  it("closes on Escape, and leaves nothing marked", async () => {
    rpc.callAgentd.mockResolvedValue({ occurrences: [hit("a", "t1")], revision: "r", searchedThroughSeq: 9, compactedPrefixOmitted: false });
    const { field, onClose } = view();
    fireEvent.change(field, { target: { value: "parser" } });
    await screen.findByText("1 / 1");
    // Painted a frame after the count shows: under the full suite's load the
    // count came first.
    await waitFor(() => expect(painted.size).toBe(2));
    await act(async () => { fireEvent.keyDown(field, { key: "Escape" }); });
    expect(onClose).toHaveBeenCalled();
    expect(painted.size).toBe(0);
  });
});

it("keeps only so much either side of a hit read from the record, joining a word streamed in two chunks", () => {
  const long = "x".repeat(400);
  const shown = earlyHit({
    events: [
      { sessionId: "s", seq: 4, turnId: "t", event: { type: "agent_message_chunk", text: `${long} the pa` } },
      { sessionId: "s", seq: 5, turnId: "t", event: { type: "agent_message_chunk", text: `rser and ${long}` } },
    ],
    targetSeq: 5, windowAfterSeq: 5, nextAfterSeq: 5, hasMoreBefore: false, hasMoreAfter: false, compactedPrefixOmitted: false, revision: "r", searchedThroughSeq: 5,
  }, { id: "o", turnId: "t", speaker: "agent", seq: 5, snippet: "", offset: 0, length: 6, ranges: [{ seq: 4, offset: 405, length: 2 }, { seq: 5, offset: 0, length: 4 }] });
  expect(shown.parts.filter((part) => part.mark).map((part) => part.text)).toEqual(["pa", "rser"]);
  expect(shown.parts[0].text.startsWith("…")).toBe(true);
  expect(shown.parts[0].text.length).toBe(161);
  expect(shown.parts.at(-1)!.text.endsWith("…")).toBe(true);
  expect(shown.prompt).toBeUndefined();
});
