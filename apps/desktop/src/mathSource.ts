/**
 * The formulas an Agent writes in an answer's Markdown. Markdown knows nothing of them: it takes the backslash from
 * `\(`, and reads the stars of `$a*b*c$` as emphasis. So they are found in the
 * source first, and each is covered, before Markdown parses it, by a mask of
 * the same length made of characters no text may hold: every block keeps its
 * offsets in the source (`data-src-start`, answerSelection.ts), and a table's
 * cell is not cut at the `|` of a formula.
 *
 * A dollar is more often money or a shell's variable than a formula, so one is
 * taken only under the rules of `singleDollar`; what is unsure stays the text
 * it was.
 */

export interface MathSpan {
  start: number;
  end: number;
  tex: string;
  display: boolean;
}

interface MarkdownNode {
  type: string;
  value?: string;
  alt?: string | null;
  title?: string | null;
  url?: string;
  children?: MarkdownNode[];
  data?: Record<string, unknown>;
}

export interface MaskedMath {
  markdown: string;
  /** Puts the formulas back into the parsed tree; none without a formula. */
  plugin?: () => (tree: MarkdownNode) => void;
}

/** The element a formula is drawn as (RichMessage.tsx). */
export const MATH_ELEMENT = "synchord-math";

const MAX_TEX = 8_000;
const MAX_INLINE_TEX = 1_000;
/** Two digits name a formula in its mask, and the shortest formula has room for no more. */
const MASK_BASE = 30;
const MAX_FORMULAS = MASK_BASE * MASK_BASE;
const MASK_START = 0xfdd0;
const MASK_DIGIT = 0xfdd1;
const MASK_FILL = 0xfdef;
const MASK_RUN = /﷐([﷑-﷮])([﷑-﷮])﷯*/g;
const NONCHARACTER = /[﷐-﷯]/;

const LIST_MARKERS = String.raw`(?:(?:[-+*]|\d{1,9}[.)])\s+)*`;
const FENCE_OPENING = new RegExp(String.raw`^[\s>]*${LIST_MARKERS}(\`{3,}|~{3,})(.*)$`);
const FENCE_CLOSING = /^[\s>]*(`{3,}|~{3,})\s*$/;
const LIST_ITEM = /^\s*(?:[-+*]|\d{1,9}[.)])\s/;
const BEFORE_A_LONE_FORMULA = new RegExp(String.raw`^[\s>]*${LIST_MARKERS}$`);
const WEB_ADDRESS = /https?:\/\/[^\s<>]*/iy;
const WIDE_TEXT = /[　-鿿가-힯豈-﫿＀-￯]/;

/** Where the fenced and indented code blocks lie: nothing in them is a formula. */
function codeBlocks(source: string): (readonly [number, number])[] {
  const blocks: (readonly [number, number])[] = [];
  let fence: { mark: string; length: number; start: number } | undefined;
  let indented: number | undefined;
  let afterBlank = true;
  let inList = false;
  for (let start = 0; start <= source.length;) {
    const newline = source.indexOf("\n", start);
    const end = newline < 0 ? source.length : newline;
    const line = source.slice(start, end);
    const blank = line.trim() === "";
    if (fence) {
      const closing = FENCE_CLOSING.exec(line)?.[1];
      if (closing?.startsWith(fence.mark) && closing.length >= fence.length) {
        blocks.push([fence.start, end]);
        fence = undefined;
      }
    } else {
      if (indented !== undefined && !blank && !/^(?: {4}|\t)/.test(line)) {
        blocks.push([indented, start]);
        indented = undefined;
      }
      if (indented === undefined) {
        const opening = FENCE_OPENING.exec(line);
        const mark = opening?.[1];
        if (mark && !(mark.startsWith("`") && opening?.[2]?.includes("`"))) fence = { mark: mark.charAt(0), length: mark.length, start };
        else if (afterBlank && !inList && !blank && /^(?: {4}|\t)/.test(line)) indented = start;
      }
      if (LIST_ITEM.test(line)) inList = true;
      else if (!blank && !/^\s/.test(line)) inList = false;
    }
    afterBlank = blank;
    start = end + 1;
  }
  if (fence) blocks.push([fence.start, source.length]);
  if (indented !== undefined) blocks.push([indented, source.length]);
  return blocks;
}

/** Where `mark` closes a formula: past an escaped character, and never across a blank line. */
function closing(source: string, mark: string, from: number, limit: number): number {
  for (let at = from; at < limit; at += 1) {
    if (source.startsWith(mark, at)) return at;
    const char = source.charAt(at);
    if (char === "\\") at += 1;
    else if (char === "\n" && /^[ \t]*\r?\n/.test(source.slice(at + 1, at + 200))) return -1;
  }
  return -1;
}

function aloneOnItsLines(source: string, start: number, end: number): boolean {
  const lineStart = source.lastIndexOf("\n", start - 1) + 1;
  const newline = source.indexOf("\n", end);
  return BEFORE_A_LONE_FORMULA.test(source.slice(lineStart, start))
    && source.slice(end, newline < 0 ? source.length : newline).trim() === "";
}

/** `$$`, which in a sentence is as likely a shell's process id: there the formula touches its delimiters. */
function doubleDollar(source: string, at: number, limit: number): MathSpan | undefined {
  const close = closing(source, "$$", at + 2, limit);
  if (close < 0) return undefined;
  const written = source.slice(at + 2, close);
  const tex = written.trim();
  if (!tex || tex.length > MAX_TEX) return undefined;
  const end = close + 2;
  if (written !== tex && !aloneOnItsLines(source, at, end)) return undefined;
  return { start: at, end, tex, display: true };
}

function looksLikeMath(tex: string): boolean {
  if (tex.length > MAX_INLINE_TEX) return false;
  if (tex.includes("\\")) return true;
  return !WIDE_TEXT.test(tex) && !/:\/\/|\]\(/.test(tex) && !/[A-Za-z]{2,}[\s,.;:!?]+[A-Za-z]{2,}/.test(tex);
}

/**
 * One `$`, on one line. It opens only after something other than a letter or
 * digit and before something other than a space; it closes only after
 * something other than a space and before something that does not carry on
 * as money, a variable or a shell's `$(...)` and `${...}` would.
 */
function singleDollar(source: string, at: number, limit: number): MathSpan | undefined {
  const first = source.charAt(at + 1);
  if (/[0-9A-Za-z$\\]/.test(source.charAt(at - 1)) || first === "" || /\s/.test(first)) return undefined;
  for (let end = at + 1; end < limit; end += 1) {
    const char = source.charAt(end);
    if (char === "\n") return undefined;
    if (char === "\\") {
      end += 1;
      continue;
    }
    if (char !== "$") continue;
    if (/\s/.test(source.charAt(end - 1)) || /[0-9A-Za-z$({]/.test(source.charAt(end + 1))) return undefined;
    const tex = source.slice(at + 1, end);
    return looksLikeMath(tex) ? { start: at, end: end + 1, tex, display: false } : undefined;
  }
  return undefined;
}

function formulaAt(source: string, at: number, limit: number): MathSpan | undefined {
  if (source.charAt(at) === "$") return source.charAt(at + 1) === "$" ? doubleDollar(source, at, limit) : singleDollar(source, at, limit);
  const kind = source.charAt(at + 1);
  if (kind !== "(" && kind !== "[") return undefined;
  const close = closing(source, kind === "(" ? "\\)" : "\\]", at + 2, limit);
  const tex = close < 0 ? "" : source.slice(at + 2, close).trim();
  return tex && tex.length <= MAX_TEX ? { start: at, end: close + 2, tex, display: kind === "[" } : undefined;
}

function afterCodeSpan(source: string, at: number, limit: number): number {
  let run = 1;
  while (source.charAt(at + run) === "`") run += 1;
  for (let search = at + run; search < limit;) {
    const next = source.indexOf("`", search);
    if (next < 0 || next >= limit) break;
    let length = 1;
    while (source.charAt(next + length) === "`") length += 1;
    if (length === run && !/\n[ \t]*\r?\n/.test(source.slice(at, next))) return next + length;
    search = next + length;
  }
  return at + run;
}

function afterLinkDestination(source: string, open: number, limit: number): number {
  let depth = 0;
  for (let at = open; at < limit && source.charAt(at) !== "\n"; at += 1) {
    const char = source.charAt(at);
    if (char === "\\") at += 1;
    else if (char === "(") depth += 1;
    else if (char === ")" && --depth === 0) return at + 1;
  }
  return open + 1;
}

/** Past what is not a formula at `at`: an escape, code, a link's address. */
function next(source: string, at: number, limit: number): number {
  const char = source.charAt(at);
  if (char === "\\") return at + 2;
  if (char === "$") return source.charAt(at + 1) === "$" ? at + 2 : at + 1;
  if (char === "`") return afterCodeSpan(source, at, limit);
  if (char === "]" && source.charAt(at + 1) === "(") return afterLinkDestination(source, at + 1, limit);
  if (char === "h" || char === "H") {
    WEB_ADDRESS.lastIndex = at;
    const address = WEB_ADDRESS.exec(source);
    if (address) return at + address[0].length;
  }
  return at + 1;
}

export function findMath(source: string): MathSpan[] {
  if (!/\$|\\[([]/.test(source) || NONCHARACTER.test(source)) return [];
  const blocks = codeBlocks(source);
  const spans: MathSpan[] = [];
  let block = 0;
  for (let at = 0; at < source.length && spans.length < MAX_FORMULAS;) {
    while ((blocks[block]?.[1] ?? Infinity) <= at) block += 1;
    const code = blocks[block];
    if (code && at >= code[0]) {
      at = code[1];
      continue;
    }
    const limit = code ? code[0] : source.length;
    const char = source.charAt(at);
    const span = char === "$" || char === "\\" ? formulaAt(source, at, limit) : undefined;
    if (span) spans.push(span);
    at = span ? span.end : next(source, at, limit);
  }
  return spans;
}

function maskOf(index: number, length: number): string {
  const digits = String.fromCharCode(MASK_DIGIT + Math.floor(index / MASK_BASE), MASK_DIGIT + (index % MASK_BASE));
  return String.fromCharCode(MASK_START) + digits + String.fromCharCode(MASK_FILL).repeat(length - 3);
}

function formulaNode(span: MathSpan): MarkdownNode {
  return {
    type: "synchordMath",
    children: [],
    data: { hName: MATH_ELEMENT, hProperties: { tex: span.tex, mode: span.display ? "display" : "inline" } },
  };
}

/** The source with its formulas masked, and the step that brings them back once it is parsed. */
export function maskMath(source: string): MaskedMath {
  const spans = findMath(source);
  if (spans.length === 0) return { markdown: source };
  let markdown = "";
  let at = 0;
  spans.forEach((span, index) => {
    markdown += source.slice(at, span.start) + maskOf(index, span.end - span.start);
    at = span.end;
  });
  markdown += source.slice(at);

  const spanOf = (high: string, low: string) => spans[(high.charCodeAt(0) - MASK_DIGIT) * MASK_BASE + low.charCodeAt(0) - MASK_DIGIT];
  const written = (text: string) => text.replace(MASK_RUN, (_mask, high: string, low: string) => {
    const span = spanOf(high, low);
    return span ? source.slice(span.start, span.end) : "";
  });

  const restore = (node: MarkdownNode) => {
    for (const field of ["value", "alt", "title", "url"] as const) {
      const text = node[field];
      if (typeof text === "string") node[field] = written(text);
    }
    if (!node.children) return;
    const children: MarkdownNode[] = [];
    for (const child of node.children) {
      if (child.type !== "text" || !child.value) {
        restore(child);
        children.push(child);
        continue;
      }
      let cursor = 0;
      for (const mask of child.value.matchAll(MASK_RUN)) {
        const span = spanOf(mask[1] ?? "", mask[2] ?? "");
        if (mask.index > cursor) children.push({ type: "text", value: child.value.slice(cursor, mask.index) });
        if (span) children.push(formulaNode(span));
        cursor = mask.index + mask[0].length;
      }
      if (cursor === 0) children.push(child);
      else if (cursor < child.value.length) children.push({ type: "text", value: child.value.slice(cursor) });
    }
    node.children = children;
  };
  return { markdown, plugin: () => restore };
}
