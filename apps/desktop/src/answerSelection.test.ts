// @vitest-environment jsdom
import { describe, expect, it } from "vitest";

import { chunkRanges, selectionSource } from "./answerSelection";

// An answer's passage is named by its retained chunks, `{seq, offset,
// length}` in UTF-16 over the chunks joined exactly as they arrived.
describe("a passage of an answer, as the service names it", () => {
  it("cuts a source range into the chunks it lies in", () => {
    const chunks = [{ seq: 5, length: 4 }, { seq: 6, length: 6 }, { seq: 9, length: 3 }];
    expect(chunkRanges(chunks, 1, 3)).toEqual([{ seq: 5, offset: 1, length: 2 }]);
    expect(chunkRanges(chunks, 2, 11)).toEqual([{ seq: 5, offset: 2, length: 2 }, { seq: 6, offset: 0, length: 6 }, { seq: 9, offset: 0, length: 1 }]);
    expect(chunkRanges(chunks, 10, 13)).toEqual([{ seq: 9, offset: 0, length: 3 }]);
  });

  function drawn(html: string) {
    const root = document.createElement("div");
    root.innerHTML = html;
    document.body.append(root);
    return root;
  }
  function choose(node: Node, from: number, to: number, endNode: Node = node) {
    const range = document.createRange();
    range.setStart(node, from); range.setEnd(endNode, to);
    const selection = window.getSelection()!;
    selection.removeAllRanges(); selection.addRange(range);
    return selection;
  }

  it("takes words chosen inside one block back to the source exactly, and else the whole blocks", () => {
    const source = "First **bold** words here.\n\nSecond paragraph.";
    const root = drawn('<p data-src-start="0" data-src-end="26">First <strong>bold</strong> words here.</p><p data-src-start="28" data-src-end="45">Second paragraph.</p>');
    const [first, second] = [...root.querySelectorAll("p")];
    // Plain words, found once in their block's source.
    expect(selectionSource(choose(first.lastChild!, 1, 6), root, source)).toEqual({ start: 15, end: 20 });
    // Words split by markup are not in the source as written: their whole block.
    expect(selectionSource(choose(first.firstChild!, 0, 2, first.childNodes[1].firstChild!), root, source)).toEqual({ start: 0, end: 26 });
    // Across blocks: from the first block's start to the last one's end.
    expect(selectionSource(choose(first.lastChild!, 1, 3, second.firstChild!), root, source)).toEqual({ start: 0, end: 45 });
    root.remove();
  });

  it("gives nothing for an empty choice or one outside the answer", () => {
    const root = drawn('<p data-src-start="0" data-src-end="5">Hello</p>');
    const outside = drawn("<p>Elsewhere</p>");
    const text = root.querySelector("p")!.firstChild!;
    expect(selectionSource(choose(text, 2, 2), root, "Hello")).toBeUndefined();
    expect(selectionSource(choose(outside.querySelector("p")!.firstChild!, 0, 3), root, "Hello")).toBeUndefined();
    root.remove(); outside.remove();
  });
});
