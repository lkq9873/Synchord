/**
 * A sign-in terminal's screen as words, for the phone (`signIn.ts`). Enough
 * of a terminal to keep what a sign-in shows last: lines, carriage returns,
 * backspaces, erasing and moving within the screen (Claude Code's login is an
 * Ink screen that redraws itself); colours and everything else are dropped.
 * The links are kept as they come, from the words and from hyperlink codes.
 */
const MAX_LINES = 300;
const MAX_WIDTH = 4000;
const MAX_LINKS = 8;
const LINK = /https?:\/\/[^\s"'<>\x07\x1b]+/g;

export class TerminalText {
  private lines: string[] = [""];
  private row = 0;
  private column = 0;
  private pending = "";
  private readonly found: string[] = [];

  /** `rows`: the terminal's height, where a screen positioned absolutely begins. */
  constructor(private readonly rows = 40) {}

  write(chunk: string): void {
    const text = this.pending + chunk;
    this.pending = "";
    let index = 0;
    while (index < text.length) {
      const char = text[index];
      if (char === "\x1b") {
        const end = this.escape(text, index);
        if (end === undefined) { this.pending = text.slice(index); if (this.pending.length > 4096) this.pending = ""; return; }
        index = end; continue;
      }
      if (char === "\n") { this.newline(); }
      else if (char === "\r") { this.column = 0; }
      else if (char === "\b") { this.column = Math.max(0, this.column - 1); }
      else if (char === "\t") { this.put(" ".repeat(8 - (this.column % 8))); }
      else if (char >= " " || char > "\x7f") { this.put(char); }
      index += 1;
    }
    this.collect();
  }

  /** The screen's lines, trailing blanks dropped, the end kept within `limit`. */
  text(limit: number): string {
    const value = this.lines.map((line) => line.trimEnd()).join("\n").replace(/\n+$/, "");
    return value.length > limit ? value.slice(value.length - limit) : value;
  }

  links(): string[] { return [...this.found]; }

  private put(value: string): void {
    const line = this.lines[this.row];
    const padded = line.length < this.column ? line + " ".repeat(this.column - line.length) : line;
    this.lines[this.row] = (padded.slice(0, this.column) + value + padded.slice(this.column + value.length)).slice(0, MAX_WIDTH);
    this.column = Math.min(this.column + value.length, MAX_WIDTH);
  }

  private newline(): void {
    this.collectLine(this.row);
    this.row += 1; this.column = 0;
    if (this.row >= this.lines.length) this.lines.push("");
    if (this.lines.length > MAX_LINES) { const drop = this.lines.length - MAX_LINES; this.lines.splice(0, drop); this.row -= drop; }
  }

  /** Where an escape that starts at `start` ends, after acting on it; undefined: not all here yet. */
  private escape(text: string, start: number): number | undefined {
    const kind = text[start + 1];
    if (kind === undefined) return undefined;
    if (kind === "[") {
      let end = start + 2;
      while (end < text.length && !/[\x40-\x7e]/.test(text[end])) end += 1;
      if (end >= text.length) return undefined;
      this.csi(text.slice(start + 2, end), text[end]);
      return end + 1;
    }
    if (kind === "]") {
      // OSC: up to BEL or ST. A hyperlink (OSC 8) gives its target.
      for (let end = start + 2; end < text.length; end += 1) {
        if (text[end] === "\x07" || (text[end] === "\x1b" && text[end + 1] === "\\")) {
          const body = text.slice(start + 2, end);
          const target = /^8;[^;]*;(.+)$/.exec(body)?.[1];
          if (target) this.keep(target);
          return end + (text[end] === "\x07" ? 1 : 2);
        }
        if (text[end] === "\x1b" && text[end + 1] === undefined) return undefined;
      }
      return undefined;
    }
    // Two-character escapes (charset, keypad modes): nothing to show.
    return start + (kind === "(" || kind === ")" ? 3 : 2);
  }

  private csi(parameters: string, final: string): void {
    const numbers = parameters.replace(/^[?>=]/, "").split(";").map((value) => Number.parseInt(value, 10));
    const count = (index = 0) => (Number.isFinite(numbers[index]) && numbers[index] > 0 ? numbers[index] : 1);
    switch (final) {
      case "A": this.collectLine(this.row); this.row = Math.max(0, this.row - count()); break;
      case "B": this.row += count(); while (this.row >= this.lines.length) this.lines.push(""); break;
      case "C": this.column = Math.min(MAX_WIDTH, this.column + count()); break;
      case "D": this.column = Math.max(0, this.column - count()); break;
      case "G": this.column = Math.min(MAX_WIDTH, count() - 1); break;
      case "H": case "f": {
        this.collectLine(this.row);
        const top = Math.max(0, this.lines.length - this.rows);
        this.row = Math.min(MAX_LINES - 1, top + count(0) - 1); this.column = Math.min(MAX_WIDTH, count(1) - 1);
        while (this.row >= this.lines.length) this.lines.push("");
        break;
      }
      case "K": {
        const mode = Number.isFinite(numbers[0]) ? numbers[0] : 0;
        const line = this.lines[this.row];
        this.lines[this.row] = mode === 2 ? "" : mode === 1 ? " ".repeat(Math.min(this.column, line.length)) + line.slice(this.column) : line.slice(0, this.column);
        break;
      }
      case "J": {
        const mode = Number.isFinite(numbers[0]) ? numbers[0] : 0;
        this.collect();
        if (mode === 2 || mode === 3) { this.lines = this.lines.map(() => ""); }
        else if (mode === 0) { this.lines[this.row] = this.lines[this.row].slice(0, this.column); this.lines.length = this.row + 1; }
        break;
      }
      default: break; // colours, modes, scrolling regions: nothing to show
    }
  }

  private collect(): void { for (let row = 0; row < this.lines.length; row += 1) this.collectLine(row); }

  private collectLine(row: number): void {
    for (const match of this.lines[row]?.matchAll(LINK) ?? []) this.keep(match[0]);
  }

  private keep(link: string): void {
    const value = link.replace(/[.,;:)\]}>]+$/, "");
    if (!/^https?:\/\//.test(value) || value.length > 8192) return;
    // A link seen again whole replaces the part of it seen before.
    const known = this.found.findIndex((existing) => value.startsWith(existing) || existing.startsWith(value));
    if (known >= 0) { if (value.length > this.found[known].length) this.found[known] = value; return; }
    if (this.found.length < MAX_LINKS) this.found.push(value);
  }
}
