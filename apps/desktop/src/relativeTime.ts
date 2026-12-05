/** "5 min ago", "yesterday", in the reader's language. */
export function sinceWords(locale: string, then: number, now = Date.now()): string {
  const words = new Intl.RelativeTimeFormat(locale, { numeric: "auto", style: "short" });
  const seconds = Math.round((then - now) / 1000);
  const steps: Array<[Intl.RelativeTimeFormatUnit, number]> = [["second", 60], ["minute", 60], ["hour", 24], ["day", 7], ["week", 4.35], ["month", 12]];
  let value = seconds;
  for (const [unit, size] of steps) {
    if (Math.abs(value) < size) return words.format(Math.trunc(value), unit);
    value /= size;
  }
  return words.format(Math.trunc(value), "year");
}
