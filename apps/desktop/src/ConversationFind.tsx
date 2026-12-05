import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";

import { clearMatches, occurrencePlace, paintMatches, searchedElements, textRanges } from "./findMarks";
import type { ConversationOccurrence } from "./generated/ConversationOccurrence";
import type { ReadSearchWindowParams } from "./generated/ReadSearchWindowParams";
import type { ReadSearchWindowResponse } from "./generated/ReadSearchWindowResponse";
import type { SearchConversationParams } from "./generated/SearchConversationParams";
import type { SearchConversationResponse } from "./generated/SearchConversationResponse";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { rpcFailure } from "./reviewPresentation";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";
import { composing } from "./shortcuts";

/** Occurrences asked for at a time; the service takes 1 to 100. */
const PAGE = 50;
/** A query typed is asked once the typing pauses. */
const SETTLE_MS = 250;
/** The conversation changed under the query: start it again. */
const CHANGED = -32024;
/** Both of the service's search workers are busy: ask again in a moment. */
const BUSY = -32025;

interface Found {
  words: string;
  occurrences: ConversationOccurrence[];
  nextCursor?: string;
}

/** A hit in history the conversation has not drawn, read from its window. */
interface Early {
  id: string;
  prompt?: string;
  speaker: ConversationOccurrence["speaker"];
  parts: { text: string; mark: boolean }[];
}

const delay = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const said = (cause: unknown) => cause instanceof Error ? cause.message : String(cause);

/**
 * Find in the conversation (Ctrl+F): the service finds every occurrence in
 * the conversation's whole record (`session.searchOccurrences`), the bar steps
 * through them -- next, previous, more pages as they are needed -- and the
 * conversation scrolls to each, its words marked by the browser's own
 * highlights. One the conversation has not drawn is read from its window of
 * the record (`session.readSearchWindow`) and shown under the bar.
 */
export function ConversationFind({ sessionId, root, drawn, focusRequest, onClose }: {
  sessionId: string;
  /** The conversation's scrolling column, where the matches are drawn. */
  root: RefObject<HTMLElement | null>;
  /** Changes whenever the drawn conversation does, so the marks follow it. */
  drawn: unknown;
  /** Changes when Ctrl+F asks for the field again. */
  focusRequest: number;
  onClose: () => void;
}) {
  const text = useUiText().find;
  const locale = useLocale();
  const field = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<Found>();
  const [index, setIndex] = useState(-1);
  const [busy, setBusy] = useState<"searching" | "more">();
  const [error, setError] = useState<string>();
  const [early, setEarly] = useState<Early>();
  // Each query, and each page asked for it, belongs to one generation: a reply
  // to an older one is dropped.
  const generation = useRef(0);

  useEffect(() => {
    field.current?.focus();
    field.current?.select();
  }, [focusRequest]);

  /** Ask for the first page, or the one after `previous`; a changed conversation starts the query again. */
  const ask = useCallback(async (words: string, own: number, previous?: Found): Promise<Found | undefined> => {
    let after = previous;
    for (let attempt = 0; attempt < 4; attempt += 1) {
      try {
        const params: SearchConversationParams = { sessionId, query: words, limit: PAGE, ...(after?.nextCursor ? { cursor: after.nextCursor } : {}) };
        const page = await callAgentd<SearchConversationResponse>("session.searchOccurrences", params);
        if (own !== generation.current) return undefined;
        const next: Found = { words, occurrences: [...(after?.occurrences ?? []), ...page.occurrences], nextCursor: page.nextCursor };
        setFound(next);
        setBusy(undefined);
        return next;
      } catch (cause) {
        if (own !== generation.current) return undefined;
        const failure = rpcFailure(said(cause));
        if (failure.code === BUSY) { await delay(300 * (attempt + 1)); continue; }
        if (failure.code === CHANGED && attempt < 3) { after = undefined; continue; }
        setBusy(undefined);
        setError(serviceMessage(locale, failure.message));
        return undefined;
      }
    }
    setBusy(undefined);
    setError(text.busy);
    return undefined;
  }, [locale, sessionId, text.busy]);

  useEffect(() => {
    const words = query.trim();
    const own = ++generation.current;
    setError(undefined);
    setEarly(undefined);
    setFound(undefined);
    setIndex(-1);
    if (!words) { setBusy(undefined); return; }
    setBusy("searching");
    const timer = setTimeout(() => {
      void ask(words, own).then((next) => { if (next && own === generation.current) setIndex(next.occurrences.length ? 0 : -1); });
    }, SETTLE_MS);
    return () => clearTimeout(timer);
  }, [ask, query]);

  // Every drawn match marked, the current one more strongly.
  useEffect(() => {
    const container = root.current;
    if (!container || !found?.occurrences.length) { clearMatches(); return; }
    const place = index >= 0 ? occurrencePlace(container, found.occurrences, index, found.words) : {};
    paintMatches(textRanges(searchedElements(container), found.words), place.range);
  }, [drawn, found, index, root]);
  useEffect(() => () => clearMatches(), []);

  // The conversation goes to the current one; one it has not drawn is read from the record.
  useEffect(() => {
    const container = root.current;
    const occurrence = found?.occurrences[index];
    if (!container || !found || !occurrence) return;
    const place = occurrencePlace(container, found.occurrences, index, found.words);
    const target = place.range?.startContainer.parentElement ?? place.turn;
    if (target) {
      setEarly(undefined);
      target.scrollIntoView?.({ block: "center" });
      return;
    }
    const own = generation.current;
    const params: ReadSearchWindowParams = { sessionId, occurrenceId: occurrence.id, beforeEvents: 0, afterEvents: 0 };
    callAgentd<ReadSearchWindowResponse>("session.readSearchWindow", params).then((window) => {
      if (own === generation.current) setEarly(earlyHit(window, occurrence));
    }, (cause: unknown) => {
      if (own !== generation.current) return;
      const failure = rpcFailure(said(cause));
      // Changed since it was found: the query starts again.
      if (failure.code === CHANGED) { setFound(undefined); setIndex(-1); void ask(found.words, own).then((next) => { if (next && own === generation.current) setIndex(next.occurrences.length ? 0 : -1); }); }
      else setError(serviceMessage(locale, failure.message));
    });
  }, [ask, found, index, locale, root, sessionId]);

  async function step(delta: 1 | -1) {
    if (!found || busy) return;
    const count = found.occurrences.length;
    if (!count) return;
    if (delta === 1 && index >= count - 1 && found.nextCursor) {
      setBusy("more");
      const own = generation.current;
      const next = await ask(found.words, own, found);
      if (next && own === generation.current) setIndex(next.occurrences.length > count ? count : 0);
      return;
    }
    setIndex((index + delta + count) % count);
  }

  function close() {
    generation.current += 1;
    clearMatches();
    onClose();
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (composing(event)) return;
    if (event.key === "Enter") { event.preventDefault(); void step(event.shiftKey ? -1 : 1); }
    else if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); close(); }
  }

  const count = found?.occurrences.length ?? 0;
  const status = busy === "searching" ? text.searching
    : busy === "more" ? text.loadingMore
      : !query.trim() || error ? ""
        : !found ? ""
          : count === 0 ? text.none
            : text.count(index + 1, count, Boolean(found.nextCursor));
  return (
    <div aria-label={text.label} className="conversation-find" role="search">
      <div className="conversation-find-bar">
        <Icon name="search" size={13} />
        <input aria-label={text.field} onChange={(event) => setQuery(event.target.value)} onKeyDown={onKeyDown} placeholder={text.placeholder} ref={field} type="text" value={query} />
        <span aria-live="polite" className="conversation-find-count">{status}</span>
        <button aria-label={text.previous} className="conversation-find-step is-previous" disabled={!count || Boolean(busy)} onClick={() => void step(-1)} title={`${text.previous} (Shift+Enter)`} type="button"><Icon name="chevron" size={13} /></button>
        <button aria-label={text.next} className="conversation-find-step is-next" disabled={!count || Boolean(busy)} onClick={() => void step(1)} title={`${text.next} (Enter)`} type="button"><Icon name="chevron" size={13} /></button>
        <button aria-label={text.close} className="conversation-find-close" onClick={close} title={`${text.close} (Esc)`} type="button"><Icon name="close" size={12} /></button>
      </div>
      {error && <p className="conversation-find-note" role="alert">{error}</p>}
      {early && <div className="conversation-find-early" role="note">
        <small>{text.notDrawn}</small>
        {early.prompt && <p className="conversation-find-early-prompt"><strong>{text.you}</strong> {early.prompt}</p>}
        <p><strong>{early.speaker === "you" ? text.you : text.agent}</strong> {early.parts.map((part, at) => part.mark ? <mark key={at}>{part.text}</mark> : <span key={at}>{part.text}</span>)}</p>
      </div>}
    </div>
  );
}

/** What a hit the conversation has not drawn said, around its words, from its window of the record. */
export function earlyHit(window: ReadSearchWindowResponse, occurrence: ConversationOccurrence): Early {
  const AROUND = 160;
  const bySeq = new Map(window.events.map((event) => [event.seq, event.event]));
  // The matching events' words in order -- a word streamed in two chunks has a
  // range in each -- with what was found marked.
  const parts: Early["parts"] = [];
  for (const seq of [...new Set(occurrence.ranges.map((range) => range.seq))].sort((a, b) => a - b)) {
    const event = bySeq.get(seq);
    const words = event?.type === "agent_message_chunk" ? event.text : event?.type === "turn_started" ? event.prompt : "";
    let at = 0;
    for (const range of occurrence.ranges.filter((item) => item.seq === seq).sort((a, b) => a.offset - b.offset)) {
      parts.push({ text: words.slice(at, range.offset), mark: false });
      parts.push({ text: words.slice(range.offset, range.offset + range.length), mark: true });
      at = range.offset + range.length;
    }
    parts.push({ text: words.slice(at), mark: false });
  }
  // Only so much either side of the words found.
  const first = parts.findIndex((part) => part.mark);
  const last = parts.map((part) => part.mark).lastIndexOf(true);
  const before = first < 0 ? "" : parts.slice(0, first).map((part) => part.text).join("");
  const after = first < 0 ? "" : parts.slice(last + 1).map((part) => part.text).join("");
  const shown = first < 0 ? [] : [
    { text: before.length > AROUND ? `…${before.slice(-AROUND)}` : before, mark: false },
    ...parts.slice(first, last + 1),
    { text: after.length > AROUND ? `${after.slice(0, AROUND)}…` : after, mark: false },
  ];
  const start = window.turnStart?.event;
  const prompt = start?.type === "turn_started" && occurrence.speaker === "agent" ? start.prompt.replace(/\s+/gu, " ").trim() : undefined;
  return {
    id: occurrence.id,
    speaker: occurrence.speaker,
    prompt: prompt && prompt.length > 120 ? `${prompt.slice(0, 120)}…` : prompt || undefined,
    parts: shown.filter((part) => part.text.length > 0).map((part) => part.mark ? part : { ...part, text: part.text.replace(/\s+/gu, " ") }),
  };
}
