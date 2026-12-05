import { uiTextFor, type Locale } from "./i18n";

/**
 * Antigravity's Auto mode (2.32.1): a command that
 * leaves the terminal sandbox is judged by a safety model on the server
 * (PolicyGuardian), whose calls are in no recorded usage. agentd says so in a
 * reading's `notes` in a few set sentences; these are those, in the reader's
 * language (`contextPanel.safety*`). Any other note is not drawn.
 */
const COUNT = /^(?:Includes|Observed) (\d+) Auto safety-model (?:command )?checks?( today)? \(PolicyGuardian\)/;
const ACTIVE = /^Auto mode is active: if a command leaves the terminal sandbox, Antigravity runs an extra server-side safety-model check/;
const GENERAL = /^Auto safety-model checks \(when a command leaves the terminal sandbox under Auto mode\) run on an extra server-side model/;

/** One of agentd's notes on Auto's safety checks, in `locale`; none for any other note. */
export function safetyCheckNote(locale: Locale, note: string): string | undefined {
  const words = uiTextFor(locale).contextPanel;
  const count = COUNT.exec(note);
  if (count) return words.safetyCount(Number(count[1]), Boolean(count[2]));
  if (ACTIVE.test(note)) return words.safetyActive;
  if (GENERAL.test(note)) return words.safetyGeneral;
  return undefined;
}

/** The safety-check notes among a reading's, translated, each once. */
export function safetyCheckNotes(locale: Locale, notes: readonly string[] | undefined): string[] {
  return [...new Set((notes ?? []).map((note) => safetyCheckNote(locale, note)).filter((line): line is string => Boolean(line)))];
}
