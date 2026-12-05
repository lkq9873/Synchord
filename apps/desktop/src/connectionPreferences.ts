/**
 * Retired: the host the last successful connection used. Nothing reads it
 * since cold start stopped depending on it; it is cleared on the next
 * connection. The desktop-data importer still accepts it, because exports and
 * backups made before 2026-09-24 can carry it or list it among the keys to
 * remove.
 */
const RETIRED_CONNECTION_KEY = "synchord.last-connected-host.v1";
export const MIGRATION_RECONNECT_PAUSED = "synchord.migration.reconnect-paused.v1";

/**
 * Cold-start connection is normal; only an explicit migration pause stops it.
 *
 * A fresh preview profile has no remembered host, which used to mean staying
 * disconnected until the user pressed Connect. The remembered host no longer
 * gates the opening attempt, while the pause set by a desktop-data import
 * still does: its copy tells the user to connect manually. An unreadable
 * store holds no pause to honor, so the attempt proceeds into the usual
 * connecting state and error flow.
 */
export function autoConnectPaused(): boolean {
  try { return localStorage.getItem(MIGRATION_RECONNECT_PAUSED) === "true"; }
  catch { return false; }
}

/** A connection succeeded: an import's pause has done its job. */
export function connectionEstablished(): void {
  try { localStorage.removeItem(MIGRATION_RECONNECT_PAUSED); localStorage.removeItem(RETIRED_CONNECTION_KEY); }
  catch { /* Connection also works without persistent browser storage. */ }
}
