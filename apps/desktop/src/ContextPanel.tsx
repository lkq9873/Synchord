import { useCallback, useEffect, useRef, useState } from "react";

import { ContextCard } from "./ContextCard";
import { ContextRing } from "./ContextRing";
import type { SessionContextReading } from "./generated/SessionContextReading";
import { contextShare } from "./sessionContext";
import { contextTone, formatTokens, type ContextReading } from "./contextUsage";
import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import { Icon } from "./Icon";
import { quotaWindowLabel } from "./agentdText";
import { useLocale, useUiText } from "./locale";
import { allowanceTone, modelPool, parseResetTime, quotaUsedPercent, resetIn } from "./quotaReadings";
import { useSessionQuota } from "./SessionQuotaStrip";
import { useComposerPopoverPosition } from "./useComposerPopoverPosition";
import { useDismissablePopover } from "./useDismissablePopover";

/** Where a conversation's allowance comes from: the conversation itself, or
 *  the last reading of its Agent's account. */
export type AllowanceSource =
  | { kind: "live"; sessionId: string; connected: boolean;
      /** Read afresh each time it is opened: Antigravity's meter is the server's, asked for, never pushed. */
      readOnOpen?: boolean }
  | { kind: "account"; quotas?: readonly AgentQuotaWindow[]; observedAtMs?: number; reading: boolean; onRead?: () => void;
      /** The conversation's model: only the pool it draws on is shown, where the account names one. */
      model?: string };

/**
 * The composer's context control, as Claude's desktop draws it: the ring,
 * and on a click the window's fill, a way to compact it, and the plan's
 * allowance. An Agent that reports no window --
 * Antigravity -- still gets the control, for its allowance.
 */
export function ContextControl({ reading: snapshotReading, context, agentName, allowance, canCompact, canShowDetails, busy, onCompact, onShowDetails, onOpenUsage }: {
  reading?: ContextReading;
  /** The service's reading (`session.context`): read when the card opens, pushed when it changes. */
  context?: { reading?: SessionContextReading; read: () => void };
  agentName: string;
  allowance: AllowanceSource;
  canCompact: boolean;
  canShowDetails: boolean;
  /** A turn is running: compaction and the breakdown wait for it. */
  busy: boolean;
  onCompact: () => void;
  onShowDetails: () => void;
  onOpenUsage: () => void;
}) {
  const text = useUiText();
  const copy = text.contextPanel;
  const [open, setOpen] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  const card = context?.reading;
  const popoverStyle = useComposerPopoverPosition(container, open, card ? 380 : 340);
  // The ring reads the service's reading where there is one; the snapshot's otherwise.
  const share = contextShare(card);
  const reading: ContextReading | undefined = share ? { used: share.used, size: share.window, fraction: share.fraction } : snapshotReading;
  const read = context?.read;
  useEffect(() => { if (open) read?.(); }, [open, read]);
  const close = useCallback(() => setOpen(false), []);
  useDismissablePopover(container, open, close);
  const percent = reading ? Math.round(reading.fraction * 100) : undefined;
  return <div className="composer-mode-picker context-control" ref={container}>
    <button aria-expanded={open} aria-label={reading ? `${text.workbench.contextUsage}: ${percent}%` : copy.usageOnly} className="context-control-trigger" onClick={() => setOpen((current) => !current)} title={reading ? `${text.workbench.contextUsage} · ${formatTokens(reading.used)} / ${formatTokens(reading.size)}` : copy.usageOnly} type="button">
      {reading ? <ContextRing label={text.workbench.contextUsage} reading={reading} /> : <Icon name="gauge" size={15} />}
    </button>
    {open && <div aria-label={copy.title} className="composer-mode-popover context-popover" role="group" style={popoverStyle}>
      {card ? <section className="context-popover-section"><ContextCard agentName={agentName} busy={busy} onCompact={() => { close(); onCompact(); }} reading={card} /></section> : <section className="context-popover-section">
        <div className="context-popover-row"><strong>{copy.title}</strong>
          <span>{reading ? copy.usedOf(formatTokens(reading.used), formatTokens(reading.size), percent ?? 0) : copy.notReported(agentName)}</span></div>
        {reading && <>
          <div className={`context-meter ${contextTone(reading.fraction)}`} role="meter" aria-label={copy.title} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent}><span style={{ width: `${percent}%` }} /></div>
          <div className="context-popover-row is-quiet"><span>{copy.left(formatTokens(Math.max(0, reading.size - reading.used)))}</span>
            {canCompact && <button className="text-button" disabled={busy} onClick={() => { close(); onCompact(); }} title={busy ? copy.waitForTurn : copy.compactHint} type="button">{copy.compact}</button>}</div>
        </>}
        {!reading && canCompact && <div className="context-popover-row is-quiet"><span>{copy.compactHint}</span>
          <button className="text-button" disabled={busy} onClick={() => { close(); onCompact(); }} title={busy ? copy.waitForTurn : undefined} type="button">{copy.compact}</button></div>}
      </section>}
      <section className="context-popover-section">
        <button className="context-popover-heading" onClick={() => { close(); onOpenUsage(); }} type="button"><strong>{copy.usage(agentName)}</strong><Icon name="chevron" size={13} /></button>
        {allowance.kind === "live" ? <LiveAllowance connected={allowance.connected} readOnOpen={allowance.readOnOpen} sessionId={allowance.sessionId} />
          : <AccountAllowance observedAtMs={allowance.observedAtMs} onRead={allowance.onRead} quotas={allowance.quotas && modelPool(allowance.quotas, allowance.model)} reading={allowance.reading} />}
      </section>
      {canShowDetails && !card && <button className="context-popover-footer" disabled={busy} onClick={() => { close(); onShowDetails(); }} title={busy ? copy.waitForTurn : undefined} type="button">{copy.details}</button>}
    </div>}
  </div>;
}

/** The conversation's own reading. A Muse Code conversation's host has none
 *  before its first model call and starts from the last one any Muse
 *  conversation received, so each reading says when it was reported. */
function LiveAllowance({ sessionId, connected, readOnOpen = false }: { sessionId: string; connected: boolean; readOnOpen?: boolean }) {
  const copy = useUiText().contextPanel;
  const { quota, status, refresh } = useSessionQuota(sessionId, connected);
  // Opening is the ask: the reading drawn is the one the server gives now.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { if (readOnOpen && connected) void refresh(); }, [readOnOpen, connected, sessionId]);
  const windows = quota?.windows ?? [];
  if (windows.length === 0) return <p className="context-popover-note">{status === "loading" ? copy.reading : copy.notRead}</p>;
  return <><UsageBars quotas={windows} /><ReportedAt at={quota?.readAtMs} /></>;
}

/** The last reading of the Agent's account; one the Agent reported earlier,
 *  as Muse Code's, says when. */
function AccountAllowance({ quotas, observedAtMs, reading, onRead }: { quotas?: readonly AgentQuotaWindow[]; observedAtMs?: number; reading: boolean; onRead?: () => void }) {
  const copy = useUiText().contextPanel;
  return <>
    {quotas && quotas.length > 0 ? <UsageBars quotas={quotas} /> : <p className="context-popover-note">{reading ? copy.reading : quotas ? copy.noAllowance : copy.notRead}</p>}
    {quotas && quotas.length > 0 && <ReportedAt at={observedAtMs} />}
    {onRead && <button className="text-button context-popover-read" disabled={reading} onClick={onRead} type="button">{reading ? copy.reading : quotas ? copy.readAgain : copy.read}</button>}
  </>;
}

function ReportedAt({ at }: { at: number | undefined }) {
  const copy = useUiText().contextPanel;
  const locale = useLocale();
  if (at === undefined) return null;
  return <p className="context-popover-note">{copy.reportedAt(new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "short" }).format(at))}</p>;
}

/** Each window as the used share of its allowance, with when it resets. */
function UsageBars({ quotas }: { quotas: readonly AgentQuotaWindow[] }) {
  const copy = useUiText().contextPanel;
  const locale = useLocale();
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  return <ul className="usage-bars">{quotas.slice(0, 4).map((quota, index) => {
    const used = quotaUsedPercent(quota);
    const reset = parseResetTime(quota.resetsAt);
    const resetSince = used === undefined && reset !== undefined && reset <= Date.now();
    return <li key={`${quota.label}-${index}`}>
      <div className="context-popover-row"><span className="usage-label">{quotaWindowLabel(locale, quota.label)}</span>
        <span className="usage-facts">{reset !== undefined && !resetSince && <small>{copy.resets(resetIn(relative, reset))}</small>}<strong>{resetSince ? copy.resetSince : used === undefined ? copy.unknown : `${used}%`}</strong></span></div>
      {used !== undefined && <div className={`context-meter ${allowanceTone(used)}`}><span style={{ width: `${used}%` }} /></div>}
    </li>;
  })}</ul>;
}

