/** At most this many at once: the service's own batch limit (`nativeHistory.deleteMany`). */
export const HISTORY_BATCH_LIMIT = 100;

/**
 * Several of a History list chosen at once: a click takes or leaves one row, a Shift-click takes the
 * run from the row clicked before. A choice past the batch limit is refused
 * whole (`undefined`), never cut short without a word.
 */
export function chooseRows<T>(
  chosen: ReadonlyMap<string, T>,
  listed: readonly T[],
  keyOf: (row: T) => string,
  row: T,
  anchor: string | undefined,
  run: boolean,
): Map<string, T> | undefined {
  const next = new Map(chosen);
  const key = keyOf(row);
  const from = run && anchor !== undefined ? listed.findIndex((item) => keyOf(item) === anchor) : -1;
  const to = listed.findIndex((item) => keyOf(item) === key);
  if (from >= 0 && to >= 0) {
    for (const item of listed.slice(Math.min(from, to), Math.max(from, to) + 1)) next.set(keyOf(item), item);
  } else if (next.has(key)) next.delete(key);
  else next.set(key, row);
  return next.size > HISTORY_BATCH_LIMIT ? undefined : next;
}

/** Every listed row, up to the limit: the first ones as listed. */
export function chooseAllRows<T>(listed: readonly T[], keyOf: (row: T) => string): Map<string, T> {
  return new Map(listed.slice(0, HISTORY_BATCH_LIMIT).map((row) => [keyOf(row), row]));
}
