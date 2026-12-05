import { useState } from "react";

import { sideServiceText } from "./agentdText";
import type { DurableSession } from "./generated/DurableSession";
import { useLocale, useUiText } from "./locale";

/**
 * The side chats kept with a conversation (`session.side.list`), in its side
 * chat tab while none is open: each opened again where it was left, or
 * deleted for good after a second click. The service's warnings are what it
 * could not read, said beside the list -- never taken for an empty one. One
 * side is open beside a conversation at a time; opening another waits for the
 * open one to be closed.
 */
export function SavedSidesList({ sides, warnings, failed, busy, onOpen, onDelete }: {
  sides: readonly DurableSession[];
  warnings: readonly string[];
  /** The list could not be read at all. */
  failed?: boolean;
  /** The side being opened or deleted, whose row waits. */
  busy?: { sideSessionId: string; doing: "open" | "delete" };
  onOpen: (sideSessionId: string) => void;
  onDelete: (sideSessionId: string) => void;
}) {
  const text = useUiText().side;
  const locale = useLocale();
  const [confirming, setConfirming] = useState<string>();
  const when = (side: DurableSession) => {
    const at = side.updatedAtUnixMs || side.createdAtUnixMs;
    return at > 0 ? new Date(at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" }) : text.timeUnknown;
  };
  const newest = [...sides].sort((left, right) => (right.updatedAtUnixMs || right.createdAtUnixMs) - (left.updatedAtUnixMs || left.createdAtUnixMs));
  return (
    <section aria-label={text.savedTitle} className="saved-sides">
      <header className="saved-sides-head">
        <h3>{text.savedTitle}</h3>
        <p>{text.savedNote}</p>
      </header>
      {failed && <p className="saved-sides-warning" role="alert">{text.loadFailed}</p>}
      {warnings.map((warning) => <p className="saved-sides-warning" key={warning}>{sideServiceText(locale, warning)}</p>)}
      {newest.length === 0
        ? !failed && <p className="saved-sides-empty">{text.savedEmpty}</p>
        : <ul className="saved-sides-list">
            {newest.map((side) => {
              const waiting = busy?.sideSessionId === side.sessionId;
              return (
                <li className="saved-side-row" key={side.sessionId}>
                  <div className="saved-side-name">
                    <strong>{side.title || text.untitled}</strong>
                    <small>{when(side)}</small>
                  </div>
                  {confirming === side.sessionId
                    ? <div className="side-conversation-actions" role="group" aria-label={text.deleteConfirm}>
                        <span>{text.deleteConfirm}</span>
                        <button className="button danger" disabled={Boolean(busy)} onClick={() => { setConfirming(undefined); onDelete(side.sessionId); }} type="button">{text.delete}</button>
                        <button className="button ghost" onClick={() => setConfirming(undefined)} type="button">{text.keep}</button>
                      </div>
                    : <div className="side-conversation-actions">
                        <button className="button ghost" disabled={Boolean(busy)} onClick={() => setConfirming(side.sessionId)} type="button">
                          {waiting && busy?.doing === "delete" ? text.deleting : text.delete}
                        </button>
                        <button className="button secondary" disabled={Boolean(busy)} onClick={() => onOpen(side.sessionId)} type="button">
                          {waiting && busy?.doing === "open" ? text.opening : text.open}
                        </button>
                      </div>}
                </li>
              );
            })}
          </ul>}
    </section>
  );
}
