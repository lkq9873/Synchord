import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import { quotaWindowLabel, shorterWindowsFirst } from "./agentdText";
import { useLocale, useUiText } from "./locale";

const DEFAULT_MAX_ITEMS = 4;
// Antigravity reports one window per model, fourteen of them in 2.19.1.
const MAX_ITEMS_LIMIT = 24;

export { parseResetTime, quotaRemainingPercent } from "./quotaReadings";
import { parseResetTime, quotaUsedPercent } from "./quotaReadings";

function resolveLimit(maxItems: number | undefined): number {
  if (maxItems === undefined || !Number.isFinite(maxItems)) return DEFAULT_MAX_ITEMS;
  return Math.min(Math.max(Math.floor(maxItems), 0), MAX_ITEMS_LIMIT);
}

export function QuotaWindows({ quotas, maxItems }: {
  quotas: readonly AgentQuotaWindow[];
  maxItems?: number;
}) {
  const copy = useUiText().account;
  const locale = useLocale();
  const shown = shorterWindowsFirst(quotas).slice(0, resolveLimit(maxItems));
  if (shown.length === 0) return null;
  const formatReset = new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" });
  const now = Date.now();
  return <div className="agent-account-quotas">{shown.map((quota, index) => {
    const used = quotaUsedPercent(quota);
    const reset = parseResetTime(quota.resetsAt);
    const resetSince = used === undefined && reset !== undefined && reset <= now;
    return <div className={used === 100 ? "quota-exhausted" : "quota-window"} key={`${quota.label}-${index}`}>
      <span>{quotaWindowLabel(locale, quota.label)}</span>
      <strong>{resetSince ? copy.resetSince : used === undefined ? copy.unknownQuota : copy.used.replace("{percent}", String(used))}</strong>
      {reset !== undefined && <small>{(resetSince ? copy.quotaResetAt : copy.quotaResetsAt).replace("{time}", formatReset.format(reset))}</small>}
    </div>;
  })}</div>;
}
