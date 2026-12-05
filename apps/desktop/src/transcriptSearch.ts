import type { SessionEvent } from "./generated/SessionEvent";
import { splitTeamNote } from "./teamPresentation";
import { canonicalTextEvents } from "./transcriptText";

export interface TranscriptMatch {
  /** The turn the matching text belongs to, so a result can be scrolled to. */
  turnId?: string;
  /** Who said it. */
  speaker: "you" | "agent";
  /** A window of the matching line, with the needle inside it. */
  snippet: string;
  /** Where the needle starts inside `snippet`, for highlighting. */
  offset: number;
  length: number;
}

const SNIPPET_BEFORE = 24;
const SNIPPET_AFTER = 56;

/**
 * Which text a search can see.
 *
 * Only what a person said or an Agent answered. Tool titles, command output and
 * protocol errors are deliberately excluded: they are noisy, they repeat across
 * sessions, and a search that matches them buries the sentence someone was
 * actually looking for.
 */
function searchableText(event: SessionEvent): { speaker: "you" | "agent"; text: string } | undefined {
  // A turn the Agent began itself has no words of the user's to find.
  if (event.event.type === "turn_started") return event.event.origin ? undefined : { speaker: "you", text: splitTeamNote(event.event.prompt).words };
  if (event.event.type === "agent_message_chunk") return { speaker: "agent", text: event.event.text };
  return undefined;
}

/**
 * The transcript, joined per turn, so a needle spanning two streamed chunks is
 * still found.
 *
 * An Agent's answer arrives in fragments and the split is arbitrary -- "城市"
 * can be one chunk ending in 城 and the next starting with 市. Searching the
 * chunks separately would miss it, and nobody would ever know why.
 */
export function transcriptLines(events: readonly SessionEvent[]): { turnId?: string; speaker: "you" | "agent"; text: string }[] {
  const lines: { turnId?: string; speaker: "you" | "agent"; text: string }[] = [];
  for (const event of canonicalTextEvents(events)) {
    const found = searchableText(event);
    if (!found || !found.text) continue;
    const last = lines.at(-1);
    if (last && last.speaker === found.speaker && last.turnId === (event.turnId ?? undefined)) {
      last.text += found.text;
    } else {
      lines.push({ turnId: event.turnId ?? undefined, speaker: found.speaker, text: found.text });
    }
  }
  return lines;
}

/** Every match in one session's transcript, in the order it was said. */
export function findInTranscript(
  events: readonly SessionEvent[],
  query: string,
  limit = 20,
): TranscriptMatch[] {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return [];
  const matches: TranscriptMatch[] = [];
  for (const line of transcriptLines(events)) {
    const haystack = line.text.toLocaleLowerCase();
    let at = haystack.indexOf(needle);
    while (at >= 0 && matches.length < limit) {
      const start = Math.max(0, at - SNIPPET_BEFORE);
      const end = Math.min(line.text.length, at + needle.length + SNIPPET_AFTER);
      matches.push({
        turnId: line.turnId,
        speaker: line.speaker,
        snippet: (start > 0 ? "…" : "") + line.text.slice(start, end).replace(/\s+/gu, " ").trim() + (end < line.text.length ? "…" : ""),
        offset: at - start + (start > 0 ? 1 : 0),
        length: needle.length,
      });
      at = haystack.indexOf(needle, at + needle.length);
    }
    if (matches.length >= limit) break;
  }
  return matches;
}
