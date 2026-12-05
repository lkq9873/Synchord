import { useEffect, useMemo, useState } from "react";

import { invokeHost } from "./desktopHost";
import type { WebHistoryEntry } from "./desktopHostContract";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { pageName } from "./webAddress";

/** How many visits the view reads at a time. */
const SHOWN = 200;

/**
 * Where the user's own web pages went: a panel tab listing the history
 * the host keeps on this computer, searchable, each visit opening again as a
 * page or removed on its own, and cleared from here
 * after asking.
 */
export function WebHistoryView({ onOpen }: { onOpen: (url: string) => void }) {
  const text = useUiText().tabs;
  const common = useUiText().common;
  const locale = useLocale();
  const [query, setQuery] = useState("");
  const [entries, setEntries] = useState<WebHistoryEntry[]>();
  const [failure, setFailure] = useState<string>();
  const [clearing, setClearing] = useState(false);
  const [generation, setGeneration] = useState(0);
  const when = useMemo(() => new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }), [locale]);

  useEffect(() => {
    let live = true;
    // Typing searches once it pauses.
    const timer = window.setTimeout(() => {
      invokeHost("webHistoryList", { query, limit: SHOWN })
        .then((found) => { if (live) { setEntries(found); setFailure(undefined); } })
        .catch((error: Error) => { if (live) setFailure(error.message); });
    }, query ? 150 : 0);
    return () => { live = false; window.clearTimeout(timer); };
  }, [query, generation]);

  async function remove(entry: WebHistoryEntry) {
    setEntries((current) => current?.filter((candidate) => candidate !== entry));
    try {
      await invokeHost("webHistoryRemove", { url: entry.url, visitedAtMs: entry.visitedAtMs });
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
    }
    setGeneration((value) => value + 1);
  }

  async function clear() {
    try {
      await invokeHost("webHistoryClear", undefined);
      setClearing(false);
      setGeneration((value) => value + 1);
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
    }
  }

  return (
    <section aria-label={text.history} className="web-history">
      <div className="web-history-search">
        <Icon name="search" size={14} />
        <input aria-label={text.searchHistory} onChange={(event) => setQuery(event.target.value)} placeholder={text.searchHistory} spellCheck={false} value={query} />
      </div>
      {failure && <p className="web-app-error" role="alert">{failure}</p>}
      {entries?.length === 0 && <p className="web-history-empty">{query.trim() ? text.historyNoMatch : text.historyEmpty}</p>}
      {entries && entries.length > 0 && <ul className="web-history-list">
        {entries.map((entry) => {
          let host = entry.url;
          try { host = new URL(entry.url).host; } catch { /* the address as it is */ }
          return <li key={`${entry.visitedAtMs}:${entry.url}`}>
            <button onClick={() => onOpen(entry.url)} title={entry.url} type="button">
              <strong>{pageName(entry.url, entry.title)}</strong>
              <small>{host} · {when.format(entry.visitedAtMs)}</small>
            </button>
            <button aria-label={text.removeVisit(pageName(entry.url, entry.title))} className="web-history-remove" onClick={() => void remove(entry)} title={text.removeVisit(pageName(entry.url, entry.title))} type="button"><Icon name="close" size={12} /></button>
          </li>;
        })}
      </ul>}
      {entries && entries.length > 0 && <div className="web-history-footer">
        {clearing ? <>
          <span>{text.clearHistoryConfirm}</span>
          <button className="button danger compact" onClick={() => void clear()} type="button">{text.clearHistory}</button>
          <button className="button ghost compact" onClick={() => setClearing(false)} type="button">{common.cancel}</button>
        </> : <button className="button ghost compact" onClick={() => setClearing(true)} type="button">{text.clearHistory}</button>}
      </div>}
    </section>
  );
}
