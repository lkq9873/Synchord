import { useState } from "react";

import { quotaWindowLabel } from "./agentdText";
import type { AgentKind } from "./generated/AgentKind";
import type { AgentQuotaWindow } from "./generated/AgentQuotaWindow";
import type { AllowanceReset } from "./generated/AllowanceReset";
import type { AllowanceResets as Held } from "./generated/AllowanceResets";
import type { UseAllowanceResetResponse } from "./generated/UseAllowanceResetResponse";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { quotaRemainingPercent } from "./QuotaWindows";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";

/** Whether any of an account's windows is used up, as far as they say. */
export function allowanceExhausted(quotas: readonly AgentQuotaWindow[]): boolean {
  return quotas.some((quota) => quotaRemainingPercent(quota) === 0);
}

/**
 * The resets of its allowance an account holds (Codex's earned rate-limit
 * resets): which there are, said when a window is used
 * up, and Use. Using one spends what cannot be given back, so it is asked
 * twice and never done by Synchord of itself; what the Agent then said --
 * used, nothing to reset, none left -- is shown as it said it.
 */
export function AllowanceResets({ agent, agentName, held, quotas, disabled = false, onUsed, rpc = callAgentd }: {
  agent: AgentKind;
  agentName: string;
  held: Held;
  quotas: readonly AgentQuotaWindow[];
  disabled?: boolean;
  /** Read the account again: its windows and what it still holds have changed. */
  onUsed?: () => void;
  /** The service of the side the page shows: a reset spends that side's account's. */
  rpc?: typeof callAgentd;
}) {
  const text = useUiText().allowanceResets;
  const locale = useLocale();
  const [asking, setAsking] = useState<string>();
  const [using, setUsing] = useState(false);
  const [said, setSaid] = useState<{ failed: boolean; text: string }>();
  if (held.available <= 0) return null;
  const date = new Intl.DateTimeFormat(locale, { dateStyle: "medium" });
  const exhausted = allowanceExhausted(quotas);
  // Only a count is known: one row stands for them, and the Agent takes its next.
  const rows: (AllowanceReset | undefined)[] = held.resets.length > 0 ? held.resets : [undefined];
  const windows = quotas.flatMap((quota) => {
    const remaining = quotaRemainingPercent(quota);
    return remaining === undefined ? [] : [text.window(quotaWindowLabel(locale, quota.label), 100 - remaining)];
  }).join(" · ");

  async function use(reset: AllowanceReset | undefined) {
    if (using) return;
    setUsing(true); setSaid(undefined);
    try {
      const { outcome } = await rpc<UseAllowanceResetResponse>("agent.useAllowanceReset", { agent, ...(reset ? { resetId: reset.id } : {}) });
      setSaid({ failed: outcome === "none_available", text: text.outcome[outcome](agentName) });
      setAsking(undefined);
      onUsed?.();
    } catch (cause) {
      setSaid({ failed: true, text: serviceMessage(locale, cause instanceof Error ? cause.message : String(cause)) });
    } finally { setUsing(false); }
  }

  return <div aria-label={text.title} className={`allowance-resets ${exhausted ? "is-due" : ""}`} role="group">
    <div className="allowance-resets-heading"><Icon name="reload" size={13} /><strong>{text.title}</strong><span>{text.available(held.available)}</span></div>
    {exhausted && <p className="allowance-resets-nudge" role="status">{text.nudge(agentName)}</p>}
    <ul>{rows.map((reset) => {
      const key = reset?.id ?? "next";
      return <li key={key}>
        <div className="allowance-reset-row">
          <span><strong>{reset?.title ?? text.unnamed}</strong>{reset?.description && <small>{reset.description}</small>}
            {reset?.expiresAtUnixMs !== undefined && <small>{text.expires(date.format(reset.expiresAtUnixMs))}</small>}</span>
          {asking !== key && <button className="button secondary compact" disabled={disabled || using} onClick={() => { setAsking(key); setSaid(undefined); }} type="button">{text.use}</button>}
        </div>
        {asking === key && <div className="allowance-reset-confirm" role="alertdialog" aria-label={text.confirmTitle}>
          <p>{text.confirm(agentName)}</p>
          {windows && <p>{text.now(windows)}</p>}
          {!exhausted && <p className="allowance-reset-early">{text.early}</p>}
          <div className="allowance-reset-actions">
            <button className="button primary compact" disabled={disabled || using} onClick={() => void use(reset)} type="button">{using ? text.using : text.confirmUse}</button>
            <button className="button ghost compact" disabled={using} onClick={() => setAsking(undefined)} type="button">{text.cancel}</button>
          </div>
        </div>}
      </li>;
    })}</ul>
    {said && <p className="allowance-resets-said" role={said.failed ? "alert" : "status"}>{said.text}</p>}
  </div>;
}
