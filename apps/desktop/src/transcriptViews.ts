import { createContext, useCallback, useState } from "react";

import { TRANSCRIPT_VIEWS, type TranscriptView } from "./desktopSettings";

/**
 * The view a conversation is read in (after Claude desktop's
 * transcript views): the default from Settings › Appearance, or one chosen
 * in the conversation's own menu, which changes that conversation alone.
 * Each conversation's choice is this computer's, kept in the window's
 * storage: losing it (a private window, cleared data) leaves the default.
 */
export const TranscriptViewContext = createContext<TranscriptView>("thinking");

const STORAGE_KEY = "synchord.transcriptViews.v1";
/** The most choices kept: the oldest go first. */
export const TRANSCRIPT_VIEW_LIMIT = 300;

/** The view after this one, as the shortcut goes round: Normal, Thinking, Verbose, Normal. */
export function nextTranscriptView(view: TranscriptView): TranscriptView {
  return TRANSCRIPT_VIEWS[(TRANSCRIPT_VIEWS.indexOf(view) + 1) % TRANSCRIPT_VIEWS.length];
}

function isView(value: unknown): value is TranscriptView {
  return typeof value === "string" && (TRANSCRIPT_VIEWS as readonly string[]).includes(value);
}

export function readTranscriptViews(storage?: Pick<Storage, "getItem">): Record<string, TranscriptView> {
  try {
    const value: unknown = JSON.parse((storage ?? globalThis.localStorage)?.getItem(STORAGE_KEY) ?? "{}");
    if (!value || typeof value !== "object" || Array.isArray(value)) return {};
    return Object.fromEntries(Object.entries(value).filter(([sessionId, view]) => sessionId && isView(view))) as Record<string, TranscriptView>;
  } catch {
    return {};
  }
}

export function writeTranscriptViews(views: Record<string, TranscriptView>, storage?: Pick<Storage, "setItem">) {
  try {
    (storage ?? globalThis.localStorage)?.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries(Object.entries(views).slice(-TRANSCRIPT_VIEW_LIMIT))));
  } catch {
    // Storage refused (full, or a private window): the choice lasts while the window does.
  }
}

/** Each conversation's view: its own choice, else the default. */
export function useTranscriptViews(defaultView: TranscriptView) {
  const [chosen, setChosen] = useState(() => readTranscriptViews());
  const viewOf = useCallback((sessionId?: string): TranscriptView => (sessionId ? chosen[sessionId] : undefined) ?? defaultView, [chosen, defaultView]);
  const choose = useCallback((sessionId: string, view: TranscriptView) => {
    setChosen((current) => {
      // Chosen last, kept longest.
      const { [sessionId]: _previous, ...rest } = current;
      const next = { ...rest, [sessionId]: view };
      writeTranscriptViews(next);
      return next;
    });
  }, []);
  return { viewOf, choose };
}
