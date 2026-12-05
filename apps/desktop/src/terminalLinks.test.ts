import { describe, expect, it } from "vitest";
import type { ILink, Terminal } from "@xterm/xterm";

import { trimUrl, urlLinkProvider } from "./terminalLinks";

/** Rows of a terminal buffer; a `true` flag marks a row the terminal soft-wrapped onto. */
function terminal(rows: Array<[string, boolean?]>, columns = 20): Pick<Terminal, "buffer"> {
  const lines = rows.map(([text, isWrapped = false]) => ({
    isWrapped,
    length: columns,
    getCell: (x: number) => {
      // "界" stands for a wide character: its second cell is a zero-width placeholder.
      const cells = Array.from(text).flatMap((character) => (character === "界" ? [[character, 2], ["", 0]] : [[character, 1]]));
      const [characters = "", width = 1] = cells[x] ?? [];
      return { getChars: () => characters as string, getWidth: () => width as number };
    },
  }));
  return { buffer: { active: { length: lines.length, getLine: (y: number) => lines[y] } } } as unknown as Pick<Terminal, "buffer">;
}

function linksOn(source: Pick<Terminal, "buffer">, row: number): ILink[] {
  let found: ILink[] | undefined;
  urlLinkProvider(source, { activate: () => undefined }).provideLinks(row, (links) => { found = links; });
  return found ?? [];
}

describe("terminal URL links", () => {
  it("links one URL the terminal wrapped over several rows, from any of them", () => {
    const source = terminal([
      ["visit: https://auth.o"],
      ["penai.com/codex/devi", true],
      ["ce then enter a code"],
    ], 21);
    for (const row of [1, 2]) {
      expect(linksOn(source, row).map(({ text, range }) => ({ text, range }))).toEqual([{
        text: "https://auth.openai.com/codex/devi",
        range: { start: { x: 8, y: 1 }, end: { x: 20, y: 2 } },
      }]);
    }
    expect(linksOn(source, 3)).toEqual([]);
  });

  it("maps cells past wide characters and links only https", () => {
    const source = terminal([["界 https://x.ai/a http://local"]], 40);
    expect(linksOn(source, 1).map(({ text, range }) => ({ text, range }))).toEqual([{
      text: "https://x.ai/a",
      range: { start: { x: 4, y: 1 }, end: { x: 17, y: 1 } },
    }]);
  });

  it("leaves sentence punctuation and unmatched closers out of the URL", () => {
    expect(trimUrl("https://example.com/a.")).toBe("https://example.com/a");
    expect(trimUrl("https://example.com/a).")).toBe("https://example.com/a");
    expect(trimUrl("https://en.wikipedia.org/wiki/Rust_(language)")).toBe("https://en.wikipedia.org/wiki/Rust_(language)");
    expect(trimUrl("https://example.com/a]!")).toBe("https://example.com/a");
  });
});
