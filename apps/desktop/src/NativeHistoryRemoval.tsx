import { useState } from "react";
import { nativeHistoryText } from "./agentdText";
import type { NativeHistoryDeletionOffer } from "./generated/NativeHistoryDeletionOffer";
import { useLocale, useUiText } from "./locale";

/**
 * The second ask before a conversation leaves its Agent's own history: what
 * the service measured it removes, whether it comes back, and what has to be
 * closed first. Nothing is removed until this is confirmed (delete the CLI's and the server's history from Synchord).
 */
export function NativeHistoryRemoval({ agentName, offer, saved, openHere, heldElsewhere = false, removing, onConfirm, onCancel }: {
  agentName: string;
  offer: NativeHistoryDeletionOffer;
  /** A copy is saved in Synchord, which stays. */
  saved: boolean;
  /** The saved copy is open here now: idle, or in the middle of work. */
  openHere?: "open" | "working";
  /** Another client has it open now, as the Agent's own records say: it would write it back. */
  heldElsewhere?: boolean;
  removing: boolean;
  onConfirm: (nativeClientsClosed: boolean) => void;
  onCancel: () => void;
}) {
  const text = useUiText().nativeHistory.removal, locale = useLocale();
  const [closedElsewhere, setClosedElsewhere] = useState(false);
  const archive = offer.operation === "archive";
  const title = (archive ? text.archive : text.delete)(agentName);
  // No Agent's history is taken from under a conversation that is working.
  const working = openHere === "working";
  return <div className="native-history-removal" role="alertdialog" aria-label={title}>
    <strong>{title}</strong>
    <p>{nativeHistoryText(locale, offer.description)}</p>
    <p>{offer.reversible ? text.canUndo : text.noUndo}</p>
    {saved && <p>{archive ? text.savedKept : text.savedStays}</p>}
    {working ? <p role="alert">{text.workingHere}</p> : offer.requiresClosedHere && openHere === "open" && <p>{text.closedFirst}</p>}
    {heldElsewhere && <p role="alert">{text.heldElsewhere(agentName)}</p>}
    {offer.requiresNativeClientsClosed && <label className="native-history-removal-check">
      <input type="checkbox" checked={closedElsewhere} disabled={removing} onChange={(event) => setClosedElsewhere(event.target.checked)} />
      <span>{text.clientsClosed(agentName)}</span>
    </label>}
    <div className="native-history-removal-actions">
      <button className="button danger compact" type="button" disabled={removing || working || heldElsewhere || (offer.requiresNativeClientsClosed && !closedElsewhere)}
        onClick={() => onConfirm(closedElsewhere)}>{removing ? (archive ? text.archiving : text.deleting) : archive ? text.confirmArchive : text.confirmDelete}</button>
      <button className="button ghost compact" type="button" disabled={removing} onClick={onCancel}>{text.cancel}</button>
    </div>
  </div>;
}
