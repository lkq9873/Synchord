import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import { quotaWindowLabel, shorterWindowsFirst } from "./agentdText";
import type { Locale } from "./i18n";
import { useLocale, useUiText } from "./locale";
import { allowanceTone, parseResetTime, quotaUsedPercent } from "./quotaReadings";
// Antigravity reports one window per model pool; never more than this.
const MAX_METERS = 24;

/**
 * When a window resets, as near as the reader needs it: the time for today
 * and tomorrow, the day for anything later.
 */
export function resetMoment(resetMs: number, nowMs: number, locale: Locale): string {
  const day = (ms: number) => { const at = new Date(ms); return new Date(at.getFullYear(), at.getMonth(), at.getDate()).getTime(); };
  const days = Math.round((day(resetMs) - day(nowMs)) / 86_400_000);
  if (days === 0 || days === 1) {
    const word = new Intl.RelativeTimeFormat(locale, { numeric: "auto" }).format(days, "day");
    const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", hour12: false }).format(resetMs);
    return `${word} ${time}`;
  }
  return new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" }).format(resetMs);
}

/** When an Agent reported its windows: the time alone today, yesterday's with the word, an older one with its day. */
export function reportedMoment(atMs: number, nowMs: number, locale: Locale): string {
  const day = (ms: number) => { const at = new Date(ms); return new Date(at.getFullYear(), at.getMonth(), at.getDate()).getTime(); };
  const days = Math.round((day(atMs) - day(nowMs)) / 86_400_000);
  const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", hour12: false }).format(atMs);
  if (days === 0) return time;
  if (days === -1) return `${new Intl.RelativeTimeFormat(locale, { numeric: "auto" }).format(-1, "day")} ${time}`;
  return `${new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" }).format(atMs)} ${time}`;
}

/**
 * An account's allowance windows as meters (Usage and accounts, two to a row on its card): each window's name and
 * share used over a bar that fills as it is used, and when it resets under
 * it. The bar is quiet while there is room, amber from 80% and red when used
 * up. Windows
 * that report nothing at all are named in one quiet line under the meters,
 * with when the Agent reported the rest.
 */
export function QuotaMeters({ quotas, reportedAt, now = Date.now() }: { quotas: readonly AgentQuotaWindow[]; reportedAt?: number; now?: number }) {
  const copy = useUiText().account;
  const locale = useLocale();
  const shown = shorterWindowsFirst(quotas).slice(0, MAX_METERS);
  const silent = shown.filter((quota) => quotaUsedPercent(quota) === undefined && parseResetTime(quota.resetsAt) === undefined);
  const note = [
    silent.length > 0 && copy.silentWindows.replace("{windows}", new Intl.ListFormat(locale, { type: "conjunction" }).format(silent.map((quota) => quotaWindowLabel(locale, quota.label)))),
    reportedAt !== undefined && copy.reportedAt.replace("{time}", reportedMoment(reportedAt, now, locale)),
  ].filter(Boolean).join(" · ");
  return <>
    {silent.length < shown.length && <div className="quota-meters">{shown.filter((quota) => !silent.includes(quota)).map((quota, index) => {
      const used = quotaUsedPercent(quota);
      const reset = parseResetTime(quota.resetsAt);
      const resetSince = used === undefined && reset !== undefined && reset <= now;
      const level = ({ unknown: "unknown", neutral: "ok", warning: "low", danger: "out" } as const)[allowanceTone(used)];
      const label = quotaWindowLabel(locale, quota.label);
      // A window past its reset with no reading since has no share to show, and says when it reset.
      const share = resetSince ? copy.resetSince : used === undefined ? copy.unknownQuota : copy.used.replace("{percent}", String(used));
      const when = reset === undefined ? "" : (resetSince ? copy.quotaResetAt : copy.quotaResetsAt).replace("{time}", resetMoment(reset, now, locale));
      return <div className={`quota-meter ${level}`} key={`${quota.label}-${index}`}>
        <div className="quota-meter-top">
          <span className="quota-meter-label" title={label}>{label}</span>
          <strong className="quota-meter-share" title={share}>{used === undefined ? "—" : `${used}%`}</strong>
        </div>
        <span aria-label={`${label} ${share}`} aria-valuemax={100} aria-valuemin={0} aria-valuenow={used} className="quota-meter-bar" role="meter"><i style={{ width: `${used ?? 0}%` }} /></span>
        {when && <small className="quota-meter-reset">{when}</small>}
      </div>;
    })}</div>}
    {note && <p className="quota-meters-note">{note}</p>}
  </>;
}
