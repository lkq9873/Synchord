/**
 * A conversation exported to a file (`session.export`): the name
 * the Save dialog offers, from the conversation's title. Windows refuses some
 * characters and a few names in a file name, and one ending in a dot or a
 * space; what is left ends in `.md`.
 */
// eslint-disable-next-line no-control-regex
const REFUSED = /[\u0000-\u001f\u007f<>:"/\\|?*]+/g;
const RESERVED = /^(con|prn|aux|nul|com\d|lpt\d)(\..*)?$/i;

export function exportFileName(title: string): string {
  const base = title.replace(REFUSED, " ").replace(/\s+/g, " ").trim().slice(0, 120).replace(/[. ]+$/, "").trim();
  const stem = base && !RESERVED.test(base) ? base : "conversation";
  return /\.md$/i.test(stem) ? stem : `${stem}.md`;
}
