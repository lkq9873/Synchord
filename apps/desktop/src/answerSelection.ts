import type { ConversationMatchRange } from "./generated/ConversationMatchRange";
import type { AnswerChunk } from "./sessionHydration";

/**
 * A passage of an Agent's answer chosen for feedback: the
 * service names answer text by retained chunk, `{seq, offset, length}` in
 * UTF-16, over the chunks joined exactly as they arrived -- the Markdown
 * source, not what it is drawn as. The drawn answer marks each block with
 * where it came from in that source (`data-src-start`, `data-src-end`); a
 * selection is taken back to the source through them.
 */

/** The source offsets [start, end) as ranges of the chunks they lie in. */
export function chunkRanges(chunks: readonly AnswerChunk[], start: number, end: number): ConversationMatchRange[] {
  const ranges: ConversationMatchRange[] = [];
  let at = 0;
  for (const chunk of chunks) {
    const from = Math.max(start, at), to = Math.min(end, at + chunk.length);
    if (from < to) ranges.push({ seq: chunk.seq, offset: from - at, length: to - from });
    at += chunk.length;
    if (at >= end) break;
  }
  return ranges;
}

/** A surrogate pair is never split: the service refuses one cut in two. */
function onCodePoint(source: string, offset: number): boolean {
  if (offset <= 0 || offset >= source.length) return true;
  const before = source.charCodeAt(offset - 1);
  return !(before >= 0xd800 && before <= 0xdbff);
}

function block(node: Node | null, within: Element): HTMLElement | undefined {
  for (let element = node instanceof Element ? node : node?.parentElement ?? null; element && within.contains(element); element = element.parentElement) {
    if (element.hasAttribute("data-src-start") && element.hasAttribute("data-src-end")) return element as HTMLElement;
  }
  return undefined;
}

const offsets = (element: HTMLElement) => [Number(element.dataset.srcStart), Number(element.dataset.srcEnd)] as const;

/**
 * Where a selection inside one drawn answer lies in its source. Inside one
 * block, the chosen words themselves when they appear there once as written
 * (plain text, no markup between); otherwise the whole blocks it touches,
 * from the first to the last -- one contiguous passage either way.
 */
export function selectionSource(selection: Pick<Selection, "rangeCount" | "isCollapsed" | "getRangeAt" | "toString">, container: Element, source: string): { start: number; end: number } | undefined {
  if (selection.rangeCount === 0 || selection.isCollapsed) return undefined;
  const range = selection.getRangeAt(0);
  if (!container.contains(range.startContainer) || !container.contains(range.endContainer)) return undefined;
  const first = block(range.startContainer, container), last = block(range.endContainer, container);
  if (!first || !last) return undefined;
  const [firstStart, firstEnd] = offsets(first), [lastStart, lastEnd] = offsets(last);
  if (![firstStart, firstEnd, lastStart, lastEnd].every(Number.isFinite)) return undefined;
  const chosen = selection.toString().trim();
  if (first === last && chosen) {
    const slice = source.slice(firstStart, firstEnd);
    const at = slice.indexOf(chosen);
    if (at >= 0 && slice.indexOf(chosen, at + 1) < 0) {
      const start = firstStart + at, end = start + chosen.length;
      if (onCodePoint(source, start) && onCodePoint(source, end)) return { start, end };
    }
  }
  const start = Math.min(firstStart, lastStart), end = Math.max(firstEnd, lastEnd);
  return start < end ? { start, end } : undefined;
}
