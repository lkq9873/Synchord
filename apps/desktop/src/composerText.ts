/**
 * Insert a line break where the caret is.
 *
 * Enter sends now, so the break needs its own key, and a key that does nothing
 * visible is worse than the old pairing: `Mod+Enter` in a textarea has no
 * native behaviour to fall back on. The caret has to land after the break, or
 * the next character is typed in the wrong place -- which is the part a test
 * can hold and a glance at the screen cannot.
 */
export function insertLineBreak(
  value: string,
  selection: { start: number; end: number },
): { value: string; caret: number } {
  const length = value.length;
  const start = Math.max(0, Math.min(length, selection.start));
  const end = Math.max(start, Math.min(length, selection.end));
  return { value: `${value.slice(0, start)}\n${value.slice(end)}`, caret: start + 1 };
}
