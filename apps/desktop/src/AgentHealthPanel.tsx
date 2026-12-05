import { useCallback, useRef, useState, type ReactNode } from "react";
import { AllowanceResets } from "./AllowanceResets";
import type { callAgentd } from "./rpc";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentAuthAction } from "./generated/AgentAuthAction";
import type { AgentHealth } from "./generated/AgentHealth";
import type { AgentKind } from "./generated/AgentKind";
import { AGENT_PRODUCT_NAMES, AgentAvatar } from "./AgentIdentity";
import type { AgentPresentationPreference } from "./desktopSettings";
import { Icon } from "./Icon";
import { authMethodLabel } from "./agentdText";
import { useLocale, useUiText } from "./locale";
import { QuotaMeters } from "./QuotaMeters";
import { useDismissablePopover } from "./useDismissablePopover";

/**
 * Antigravity's windows are one per model, where every other Agent's are the
 * account's own: one model used up leaves the others to work with, so its
 * account is exhausted, or low, only when every model is.
 */
function across(health: AgentHealth, test: (remaining: number | undefined) => boolean): boolean {
  const readings = health.quotas.map((quota) => quota.remainingPercent);
  return health.id === "antigravity" ? readings.length > 0 && readings.every(test) : readings.some(test);
}
const exhausted = (remaining: number | undefined) => remaining === 0;
const low = (remaining: number | undefined) => remaining !== undefined && remaining <= 5;

/** An account's state in a word: missing, out or low on allowance, signed in or out. */
export function healthLabel(health: AgentHealth, copy: ReturnType<typeof useUiText>["account"]): string {
  if (!health.available) return copy.notInstalled;
  if (across(health, exhausted)) return copy.exhausted;
  if (across(health, low)) return copy.low;
  if (health.auth === "signed_in") return copy.signedIn;
  if (health.auth === "signed_out") return copy.signedOut;
  return copy.unknown;
}

/** What the row says beside the name: only what needs the person. Signed in, or simply installed, says nothing. */
function attention(health: AgentHealth, copy: ReturnType<typeof useUiText>["account"]): string | undefined {
  const label = healthLabel(health, copy);
  return label === copy.signedIn || label === copy.installed ? undefined : label;
}

function healthSeverity(health: AgentHealth): string {
  if (across(health, exhausted)) return "quota-exhausted";
  if (across(health, low)) return "quota-low";
  return health.auth;
}

/**
 * One card per Agent: account, plan allowance, sign-in actions, and whatever
 * the page adds for that Agent through `extra` -- the Agent status page puts
 * the installed version and its update there, so the three facts about one
 * Agent sit together. Cards follow `agents`; a reading for an Agent not in
 * that list is still shown, and an Agent without a reading yet gets a card
 * that says so rather than no card.
 */
export function AgentHealthPanel({ agents, checking, checkingAgents, connected = true, health, onAction, onInstall, onReread, presentations = [], avatars = {}, extra, rpc }: {
  agents: AgentDescriptor[];
  checking: boolean;
  /** The Agents being read now, when they are read one at a time. */
  checkingAgents?: ReadonlySet<AgentKind>;
  connected?: boolean;
  health: AgentHealth[];
  onAction: (agent: AgentKind, action: AgentAuthAction) => void;
  /** Opens where an Agent's missing component is installed. */
  onInstall?: () => void;
  /** Reads one Agent's account again, after something changed it. */
  onReread?: (agent: AgentKind) => void;
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
  extra?: (agent: AgentKind) => ReactNode;
  /** The service of the side shown, where it is not the one in front (the reset cards spend from it). */
  rpc?: typeof callAgentd;
}) {
  const text = useUiText();
  const locale = useLocale();
  const billing = text.museBilling;
  const copy = text.account;
  const disabled = checking || !connected;
  const ids = [...agents.map((agent) => agent.id), ...health.map((item) => item.id).filter((id) => !agents.some((agent) => agent.id === id))];
  return <section className="agent-health-list">
    {!connected && <p className="agent-maintenance-footnote" role="status">{text.agentMaintenance.connectAccounts}</p>}
    {ids.map((id) => {
      const descriptor = agents.find((agent) => agent.id === id);
      const reading = health.find((item) => item.id === id);
      const item: AgentHealth = reading ?? { id, available: descriptor?.available ?? false, auth: "unknown", quotas: [], detail: "", actions: [] };
      const name = descriptor?.name ?? AGENT_PRODUCT_NAMES[id];
      const muse = reading !== undefined && item.id === "muse" && item.available;
      const flag = (checkingAgents ? checkingAgents.has(id) : checking && !reading) ? copy.checking : reading ? attention(item, copy) : copy.notRead;
      const email = item.account?.email ?? item.account?.displayName;
      const line = [item.authMethod && authMethodLabel(locale, item.authMethod), item.subscription].filter(Boolean).join(" · ") || (item.available ? copy.installed : copy.unavailable);
      // One card an Agent, one column:
      // who and on what plan, then its windows two to a row.
      return <AccountCard actions={reading ? item.actions : undefined} agentName={name} disabled={disabled} key={id} onAction={(action) => onAction(item.id, action)}
        severity={reading ? healthSeverity(item) : "unread"}
        details={muse ? <><p>{item.detail}</p><p>{billing.detail}</p><p>{billing.check}</p><p>{billing.rules} <a href="https://dev.meta.ai/docs/muse-code/subscriptions" rel="noreferrer" target="_blank">{billing.docs}</a></p></>
          : <><p>{copy[item.id]}</p><p>{item.detail}</p></>}
        heading={<>
          <AgentAvatar agent={id} label={name} size={30} presentation={presentations.find((entry) => entry.agent === id)} bitmapSrc={avatars[id]} />
          <div className="agent-health-copy">
            <strong>{name}{flag && <span className="agent-health-state">{flag}</span>}</strong>
            {/* The kind of account and the plan by its whole name, "ChatGPT 账号 · ChatGPT Plus", then the address it is signed in with. */}
            <small>{line}{email && <span className="agent-health-account" title={copy.signedInAs}> · {email}</span>}</small>
          </div>
        </>}>
        {extra?.(id)}
        {/* Every window the account has: Claude Code's may be five hours, the week, a model's own week and extra usage. */}
        {item.quotas.length > 0 && <QuotaMeters quotas={item.quotas} reportedAt={item.quotasObservedAtMs} />}
        {/* Why an account shows no windows, when the service could tell (Claude Code's signed-out readings). */}
        {item.quotas.length === 0 && item.quotasUnavailableReason && !(item.auth === "signed_out" && item.quotasUnavailableReason === "unavailable_for_auth") && <NoWindows item={item} disabled={disabled} onAction={(action) => onAction(item.id, action)} />}
        {item.allowanceResets && <AllowanceResets agent={id} agentName={name} disabled={disabled} held={item.allowanceResets} onUsed={onReread && (() => onReread(id))} quotas={item.quotas} {...(rpc ? { rpc } : {})} />}
        {muse && <div className="muse-billing-note" role="note" aria-label={billing.title}>
          {item.quotas.length === 0 && <div className="agent-account-quotas">
            <div><span>{billing.allowance}</span><strong>{item.auth === "signed_in" ? billing.afterReply : billing.unknown}</strong></div>
          </div>}
          {item.authMethod === "META_API_KEY" && <div className="agent-maintenance-alert"><p>{billing.override}</p></div>}
        </div>}
        {/* Antigravity's conversations need its desktop server, which
            Synchord fetches only when asked: the reading says it is
            missing, and this is where to ask. */}
        {reading && item.id === "antigravity" && !item.available && onInstall && <div className="agent-auth-actions">
          <button className="button secondary compact" disabled={disabled} onClick={onInstall} type="button">{text.agentUpdate.installComponent}</button>
          <small>{text.agentUpdate.antigravityServerMissing}</small>
        </div>}
      </AccountCard>;
    })}
  </section>;
}

/**
 * Why an account shows no windows. Claude Code answers so for a sign-in whose
 * token lacks the scope its allowance is read with, which a background
 * refresh can leave behind (`rate_limits_available: false`): said plainly,
 * with signing in again beside it. Signed in with an API key, Bedrock or
 * Vertex, Claude Code has no plan allowance to give, and that is said instead.
 */
function NoWindows({ item, disabled, onAction }: { item: AgentHealth; disabled: boolean; onAction: (action: AgentAuthAction) => void }) {
  const text = useUiText();
  const locale = useLocale();
  const reason = item.quotasUnavailableReason!;
  const signIn = item.actions.find((action) => action.id === "sign_in");
  const planless = reason === "unavailable_for_auth" && item.authMethod && item.authMethod !== "Claude account";
  if (planless) return <p className="quota-meters-note">{text.sessionQuota.noPlanFor(authMethodLabel(locale, item.authMethod!))}</p>;
  return <div className="quota-meters-note quota-sign-in">
    <p>{text.sessionQuota.unavailableReason[reason]}</p>
    {reason === "unavailable_for_auth" && signIn && <button className="button secondary compact" disabled={disabled} onClick={() => onAction(signIn)} type="button">{text.sessionQuota.signInAgain}</button>}
  </div>;
}

/**
 * One Agent's card: its heading with what can be done behind "…" (sign in
 * or switch, sign out, the vendor's account status, how sign-in and billing
 * work), its windows and notes under it, and the explanation at its foot
 * when asked for. The menu and the explanation are hidden, not gone, while
 * closed.
 */
function AccountCard({ actions, agentName, children, details, disabled, heading, onAction, severity }: {
  actions?: AgentHealth["actions"]; agentName: string; children: ReactNode; details: ReactNode; disabled: boolean;
  heading: ReactNode; onAction: (action: AgentAuthAction) => void; severity: string;
}) {
  const text = useUiText();
  const copy = text.account;
  const [open, setOpen] = useState(false);
  const [explained, setExplained] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useDismissablePopover(ref, open, useCallback(() => setOpen(false), []));
  return <article className={`agent-health-card ${severity}`}>
    <header className="agent-health-heading">
      {heading}
      {actions && <div className="agent-account-menu" ref={ref}>
        <button aria-expanded={open} aria-haspopup="menu" aria-label={copy.more(agentName)} className="icon-button small" onClick={() => setOpen(!open)} title={copy.more(agentName)} type="button"><Icon name="more" size={16} /></button>
        <div className="agent-account-menu-popover" hidden={!open} role="menu">
          {actions.map((action) => <button className={action.destructive ? "danger" : undefined} disabled={disabled} key={action.id} onClick={() => { setOpen(false); onAction(action); }} role="menuitem" title={action.description} type="button">{action.id === "inspect_account" ? copy.inspect : action.id === "sign_out" ? copy.signOut : copy.signIn}</button>)}
          <button aria-checked={explained} onClick={() => { setOpen(false); setExplained(!explained); }} role="menuitemcheckbox" type="button">{text.agentMaintenance.accountDetails}</button>
        </div>
      </div>}
    </header>
    <div className="agent-account-body">{children}</div>
    {actions && <div className="agent-account-explained agent-maintenance-detail-body" hidden={!explained}>{details}</div>}
  </article>;
}
