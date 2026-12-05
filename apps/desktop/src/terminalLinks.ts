/**
 * Plain-text https URLs in a terminal, as links.
 *
 * xterm links only OSC 8 hyperlinks on its own. Claude Code prints its sign-in
 * URL that way; Codex and Grok Build print their device sign-in URLs as text,
 * so without this they could be copied but not clicked. A URL the terminal
 * soft-wrapped over several rows is one link. Only https is matched, because
 * the host opens nothing else.
 */
import type { IBufferCellPosition, ILink, ILinkProvider, Terminal } from "@xterm/xterm";

const URL_PATTERN = /https:\/\/[^\s"'<>`]+/g;
/** Rows one logical line may span before the search gives up on it. */
const MAX_ROWS = 64;

type LinkEvents = Pick<ILink, "activate" | "hover" | "leave">;

/** Drop what usually ends a sentence rather than a URL, and unmatched closers. */
export function trimUrl(url: string): string {
  let end = url.length;
  const count = (text: string, character: string) => text.split(character).length - 1;
  while (end > 0) {
    const last = url[end - 1];
    const text = url.slice(0, end);
    if (".,;:!?".includes(last)
      || (last === ")" && count(text, ")") > count(text, "("))
      || (last === "]" && count(text, "]") > count(text, "["))
      || (last === "}" && count(text, "}") > count(text, "{"))) {
      end -= 1;
    } else {
      break;
    }
  }
  return url.slice(0, end);
}

export function urlLinkProvider(terminal: Pick<Terminal, "buffer">, events: LinkEvents): ILinkProvider {
  return {
    provideLinks(row, callback) {
      const buffer = terminal.buffer.active;
      let first = row - 1;
      while (first > 0 && row - 1 - first < MAX_ROWS && buffer.getLine(first)?.isWrapped) first -= 1;
      let last = row - 1;
      while (last + 1 < buffer.length && last - first < MAX_ROWS && buffer.getLine(last + 1)?.isWrapped) last += 1;

      // The characters of the logical line, and the 1-based cell each came from.
      let text = "";
      const cells: IBufferCellPosition[] = [];
      for (let y = first; y <= last; y += 1) {
        const line = buffer.getLine(y);
        if (!line) break;
        for (let x = 0; x < line.length; x += 1) {
          const cell = line.getCell(x);
          if (!cell || cell.getWidth() === 0) continue;
          const characters = cell.getChars() || " ";
          for (let index = 0; index < characters.length; index += 1) cells.push({ x: x + 1, y: y + 1 });
          text += characters;
        }
      }

      const links: ILink[] = [];
      for (const match of text.matchAll(URL_PATTERN)) {
        const url = trimUrl(match[0]);
        const offset = match.index ?? 0;
        const start = cells[offset];
        const end = cells[offset + url.length - 1];
        if (url.length <= "https://".length || !start || !end || end.y < row || start.y > row) continue;
        links.push({ range: { start, end }, text: url, ...events });
      }
      callback(links.length > 0 ? links : undefined);
    },
  };
}
