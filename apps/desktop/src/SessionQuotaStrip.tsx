import type { AgentKind } from "./generated/AgentKind";
import { useEffect, useRef, useState } from "react";
import type { SessionQuota } from "./generated/SessionQuota";
import type { ReadSessionQuotaResponse } from "./generated/ReadSessionQuotaResponse";
import type { SessionQuotaNotification } from "./generated/SessionQuotaNotification";
import { quotaWindowLabel, shorterWindowsFirst } from "./agentdText";
import { useLocale, useUiText } from "./locale";
import { QuotaWindows } from "./QuotaWindows";
import { quotaUsedPercent } from "./quotaReadings";
import { callAgentd, listenAgentdNotifications } from "./rpc";

/**
 * A conversation's live allowance: the service's last reading, then each
 * notification, newest revision winning. Native Claude Code and Muse Code
 * over MSP report one per conversation.
 */
export function useSessionQuota(sessionId: string, connected: boolean) {
  const [quota, setQuota] = useState<SessionQuota>();
  const [failed, setFailed] = useState(false);
  const [requesting, setRequesting] = useState(false);
  const generation = useRef(0);
  function accept(next: SessionQuota | null) {
    if (next) setQuota((previous) => !previous || next.revision >= previous.revision ? next : previous);
  }
  useEffect(() => {
    const current = ++generation.current;
    if (!connected) return;
    setQuota(undefined); setFailed(false); setRequesting(false);
    let unlisten: (() => void) | undefined;
    // Subscribe before reading the cache. Revisions prevent an older cache
    // response from replacing a notification received while it was in flight.
    void (async () => {
      const stop = await listenAgentdNotifications((event) => {
        if (generation.current !== current || event.method !== "session.quota") return;
        const value = event.params as SessionQuotaNotification;
        if (value.sessionId === sessionId) { accept(value.quota); setFailed(false); }
      });
      if (generation.current !== current) { stop(); return; }
      unlisten = stop;
      const response = await callAgentd<ReadSessionQuotaResponse>("session.quota", { sessionId });
      if (generation.current === current) accept(response.quota);
    })().catch(() => { if (generation.current === current) setFailed(true); });
    return () => { generation.current++; unlisten?.(); };
  }, [sessionId, connected]);
  async function refresh() {
    const current = generation.current;
    setRequesting(true); setFailed(false);
    try {
      const response = await callAgentd<ReadSessionQuotaResponse>("session.quota", { sessionId, refresh: true });
      if (generation.current === current) accept(response.quota);
    } catch { if (generation.current === current) setFailed(true); }
    finally { if (generation.current === current) setRequesting(false); }
  }
  const status = !connected ? "closed" : failed ? "error" : quota?.status ?? "loading";
  return { quota, status, requesting, refresh };
}

export function SessionQuotaStrip({ sessionId, connected, expanded = false, agent, omitReason, onSignIn }: {
  sessionId: string; connected: boolean; expanded?: boolean; agent?: AgentKind;
  /** A reason its card says already, with its own way out: not said twice. */
  omitReason?: SessionQuota["unavailableReason"];
  /** Signs in again where the sign-in cannot read the allowance. */
  onSignIn?: () => void;
}) {
  const uiText = useUiText();
  const copy = uiText.sessionQuota;
  const locale = useLocale();
  const { quota, status, requesting, refresh } = useSessionQuota(sessionId, connected);
  const time = quota?.readAtMs === undefined ? undefined : new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "medium" }).format(quota.readAtMs);
  const windows = shorterWindowsFirst(quota?.windows ?? []).slice(0, 2);
  // Why the last refresh read nothing new, in the interface's words; older windows, if any, stay as they were.
  const why = quota?.unavailableReason && quota.unavailableReason !== omitReason ? copy.unavailableReason[quota.unavailableReason] : undefined;
  const summary = windows.length === 0
    ? why ?? copy.status[status]
    : windows.map((window) => {
        const used = quotaUsedPercent(window);
        return `${quotaWindowLabel(locale, window.label)} ${used === undefined ? uiText.account.unknownQuota : uiText.account.used.replace("{percent}", String(used))}`;
      }).join(" · ") + (status === "ready" ? "" : ` · ${copy.previous}`);
  const body = <>
    {(expanded || windows.length > 0) && <p>{copy.status[status]}</p>}
    {why && (expanded || windows.length > 0) && <p>{why}</p>}
    {why && quota?.unavailableReason === "unavailable_for_auth" && onSignIn && <button className="button secondary compact" disabled={!connected} onClick={onSignIn} type="button">{copy.signInAgain}</button>}
    {time && <p>{copy.received(time)}{status !== "ready" && ` · ${copy.previous}`}</p>}
    <QuotaWindows quotas={quota?.windows ?? []} maxItems={2} />
    <p>{agent === "muse" ? copy.sourceMuse : copy.source}</p>
    <button className="button ghost compact" disabled={!connected || requesting || status === "loading" || status === "closed"} onClick={() => void refresh()} type="button">{copy.refresh}</button>
  </>;
  return expanded ? <section className="session-quota expanded" aria-label={copy.title}>{body}</section>
    : <details className="session-quota"><summary><strong>{copy.title}</strong><span>{summary}</span></summary>{body}</details>;
}
