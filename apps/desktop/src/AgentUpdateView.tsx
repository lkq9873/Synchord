import { useState, type ReactNode } from "react";
import type { AgentUpdateControlState } from "./useAgentUpdate";
import type { GrokUpdateControlState } from "./useGrokUpdate";
import type { AgentInstallLocation } from "./generated/AgentInstallLocation";
import type { AgentInstallationOffer } from "./generated/AgentInstallationOffer";
import type { AgentUpdateIssue } from "./generated/AgentUpdateIssue";
import { updateRunning } from "./useUpdateOperation";
import { useUiText } from "./locale";

/** Whether dotted version `a` is later than `b` (2.26.0 after 2.22.0). */
function newerVersion(a: string, b: string): boolean {
  const parts = (version: string) => version.split(/[.+-]/).map((part) => Number.parseInt(part, 10));
  const [left, right] = [parts(a), parts(b)];
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    const [x, y] = [left[index] ?? 0, right[index] ?? 0];
    if (Number.isNaN(x) || Number.isNaN(y)) return false;
    if (x !== y) return x > y;
  }
  return false;
}

/** Shared presentation; each vendor wrapper still owns its update disclosure. */
export function AgentUpdateView({ update, identity, consequences, wait, issues, checkingLabel, checkLabel, applyLabel, missing, targetLabel, offer, location, fallback, children }: {
  update: AgentUpdateControlState | GrokUpdateControlState;
  identity?: ReactNode;
  consequences: string;
  wait: string;
  checkingLabel?: string;
  /** For a component that is not installed yet: the first step is "Install", not a check for updates. */
  checkLabel?: string;
  /** The same, for the step that fetches it; `{version}` is the one checked. */
  applyLabel?: string;
  /** And its state says nothing until a check runs: "Update available" would describe nothing installed. */
  missing?: boolean;
  /** What the offered version is, where it is not the vendor's latest (a version Synchord holds to). */
  targetLabel?: string;
  /** The official installer a check found for a component by its vendor's own script, and what it needs that is absent. */
  offer?: AgentInstallationOffer;
  /** Where a component that is not there yet will be put, as the check found it. */
  location?: AgentInstallLocation;
  issues: Record<AgentUpdateIssue, string>;
  /** The vendor's own way on Windows, said when the service's route is refused. */
  fallback?: string;
  children?: ReactNode;
}) {
  const text = useUiText();
  const copy = text.grokUpdate;
  const { snapshot, connected, pending, unavailable, refreshFailed } = update;
  const phase = snapshot?.phase ?? "idle";
  const busy = updateRunning(snapshot);
  const progressLabel = phase === "checking" ? checkingLabel ?? copy.phases.checking : copy.phases[phase];
  const state = unavailable ? "unknown" : !connected ? "offline" : phase;
  // An install that only lacks a program or two says which, instead of the
  // general "unsupported installation" the check reports it as; and nothing
  // was begun, so no update "did not finish".
  const absent = offer?.missingPrerequisites ?? [];
  // The version before an update, where the service keeps one: gone back to
  // in one click, asked once in place (Antigravity's server).
  // After going back the service keeps the one just left, newer than the
  // one in use, and says where it actually went.
  const kept = snapshot && "rollbackVersion" in snapshot ? snapshot.rollbackVersion : undefined;
  const [askingBack, setAskingBack] = useState(false);
  // The version in use when going back was asked: a success that has left it says where it went.
  const [leftFrom, setLeftFrom] = useState<string>();
  const backNow = leftFrom !== undefined && phase === "succeeded" && snapshot?.currentVersion !== undefined && snapshot.currentVersion !== leftFrom;
  const keptIsNewer = kept !== undefined && snapshot?.currentVersion !== undefined && newerVersion(kept, snapshot.currentVersion);

  return <div className="agent-update" aria-busy={busy || pending}>
    <div className="agent-update-heading">
      {identity ?? <strong className="agent-component-version">{snapshot?.currentVersion ?? text.settings.unknownVersion}</strong>}
      <div className="agent-update-toolbar">
        <span className="agent-update-state" data-state={state} role="status">{(missing && (state === "idle" || state === "available")) || absent.length > 0 ? "" : backNow ? text.agentUpdate.rolledBackState : text.agentMaintenance.states[state]}</span>
        <button className="button secondary compact" type="button" disabled={!connected || pending || busy || unavailable} onClick={update.check}>{checkLabel ?? copy.check}</button>
      </div>
    </div>
    {snapshot?.issue && <p className="agent-maintenance-alert" role="alert">{absent.length > 0 ? text.agentUpdate.missingPrerequisites(absent) : issues[snapshot.issue]}</p>}
    {/* Refused for a reason a retry would not change: the vendor's own way remains. */}
    {fallback && snapshot?.issue && absent.length === 0 && !snapshot.issue.startsWith("busy_") && !busy && <p className="agent-update-note">{text.agentUpdate.windowsFallback(fallback)}</p>}
    {unavailable && <p className="agent-maintenance-alert" role="alert">{copy.unavailable}</p>}
    {refreshFailed && <p className="agent-maintenance-alert" role="alert">{copy.refreshFailed}</p>}
    {phase === "available" && <div className="agent-update-review">
      <div><strong>{targetLabel ?? copy.target}: {snapshot?.targetVersion}</strong><p>{consequences}</p>{offer && missing && <p className="agent-update-source">{text.agentUpdate.installerSource(offer.installerUrl)}</p>}
        {/* Said before anything is fetched: the place
            is the vendor's installer's own, in the Agent's system, and is
            not chosen here. */}
        {missing && location && <p className="agent-update-source">{text.agentUpdate.installLocation(location.entry, location.files)}</p>}<p>{wait}</p></div>
      <button className="button primary compact" type="button" disabled={!connected || pending || unavailable} onClick={update.apply}>{(applyLabel ?? copy.apply).replace("{version}", snapshot?.targetVersion ?? "")}</button>
    </div>}
    {busy && <div className="agent-update-progress"><progress aria-label={progressLabel} /><p>{progressLabel}</p>{phase !== "checking" && <p>{wait}</p>}</div>}
    {(unavailable || refreshFailed) && <button className="text-button agent-update-recover" type="button" disabled={!connected || pending} onClick={update.status}>{copy.status}</button>}
    {backNow && <p className="agent-update-note" role="status">{text.agentUpdate.rolledBack(snapshot!.currentVersion!)}</p>}
    {kept && update.rollback && !busy && phase !== "available" && <div className="agent-update-rollback">
      {askingBack ? <>
        <p>{text.agentUpdate.rollbackAsk(kept)}</p>
        <div className="agent-update-rollback-actions">
          <button className="button secondary compact" type="button" disabled={!connected || pending} onClick={() => { setAskingBack(false); setLeftFrom(snapshot?.currentVersion); update.rollback?.(); }}>{text.agentUpdate.rollback(kept)}</button>
          <button className="button ghost compact" type="button" onClick={() => setAskingBack(false)}>{text.common.cancel}</button>
        </div>
      </> : <p>{keptIsNewer ? text.agentUpdate.newerKept(kept) : text.agentUpdate.rollbackKept(kept)} <button className="text-button" type="button" disabled={!connected || pending} onClick={() => setAskingBack(true)}>{text.agentUpdate.rollback(kept)}</button></p>}
    </div>}
    {children}
  </div>;
}
