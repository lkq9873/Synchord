import { useEffect, useRef } from "react";

import { Icon } from "./Icon";
import { AgentHealthPanel } from "./AgentHealthPanel";
import { AGENT_PRODUCT_NAMES, AgentAvatar } from "./AgentIdentity";
import { AgentInstallationRow } from "./AgentInstallationDetails";
import type { AgentEnvironment } from "./desktopHostContract";
import type { callAgentd } from "./rpc";
import type { AgentPresentationPreference } from "./desktopSettings";
import type { AgentAuthAction } from "./generated/AgentAuthAction";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import type { AgentKind } from "./generated/AgentKind";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { SessionQuotaStrip } from "./SessionQuotaStrip";
import type { AgentUpdates } from "./useAgentUpdates";
import type { GrokUpdateControlState } from "./useGrokUpdate";

/** The two pages the Agents' maintenance is split into. */
export type AgentPage = "updates" | "usage";

/**
 * With both services running, the side a page shows and the other a click
 * away: every button acts on the side shown,
 * and the other side's tab carries a dot while it has something to look at.
 */
export interface PageSides {
  current: AgentEnvironment;
  options: { side: AgentEnvironment; name: string; attention: boolean }[];
  onChoose: (side: AgentEnvironment) => void;
}

/**
 * Each Agent's installation, or its account and allowance, as two pages.
 * They were one page, which read every Agent's account and allowance as it
 * opened -- starting each Agent's CLI and waiting for the slowest -- even when
 * a person only came to update one, and held both in every card.
 *
 * Updates reads nothing to open: versions come from discovery, and each update
 * control checks when asked. Usage reads accounts and allowance when it opens
 * and on Refresh, one Agent at a time, each card filling as its Agent answers.
 */
export function AgentStatusDialog({ page, agents, health, checking, checkingAgents, connected, onCheck, onReread, onAction, onInstall, onClose, grokUpdate, updates, windows = false, liveSession, presentations = [], avatars = {}, sides, rpc }: {
  page: AgentPage;
  sides?: PageSides;
  /** The service of the side shown, where it is not the one in front: what the page sends itself goes there. */
  rpc?: typeof callAgentd;
  agents: AgentDescriptor[];
  health: AgentHealth[];
  checking: boolean;
  /** The Agents whose reading is on its way. */
  checkingAgents?: ReadonlySet<AgentKind>;
  connected: boolean;
  onCheck: () => void;
  /** Reads one Agent's account again, after a reset of its allowance was used. */
  onReread?: (agent: AgentKind) => void;
  onAction: (agent: AgentKind, action: AgentAuthAction) => void;
  /** From the usage page to the updates page, for a component that is missing. */
  onInstall?: () => void;
  onClose: () => void;
  grokUpdate?: GrokUpdateControlState;
  updates?: AgentUpdates;
  /** The Agents run on Windows itself (Settings, Environment). */
  windows?: boolean;
  /** The open conversation, when its Agent reports allowance per process:
   *  native Claude Code. Muse Code's card has the last reading any Muse
   *  conversation received, from the account check. */
  liveSession?: { agent: AgentKind; id: string; connected: boolean };
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
}) {
  const text = useUiText();
  const copy = text.agentStatus[page];
  const dialogRef = useModalBehavior(true, onClose);
  // Each side's accounts are read once while the page is open, when it is first shown.
  const readSides = useRef(new Set<string>());
  const shown = sides?.current ?? "";
  useEffect(() => {
    if (page !== "usage" || readSides.current.has(shown) || !connected || agents.length === 0) return;
    readSides.current.add(shown);
    onCheck();
  }, [agents.length, connected, onCheck, page, shown]);
  return <div className="dialog-backdrop" onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
    <div className={`agent-status-dialog is-${page}`} role="dialog" aria-modal="true" aria-label={copy.title} ref={dialogRef} tabIndex={-1}>
      <header>
        <div><h2>{copy.title}</h2><p>{copy.description}</p>
          {sides && <div aria-label={text.connection.sideSwitch} className="environment-segmented page-side-switch" role="group">
            {sides.options.map((option) => <button aria-pressed={sides.current === option.side} key={option.side} onClick={() => sides.onChoose(option.side)} type="button">
              {option.name}{option.attention && sides.current !== option.side && <i aria-label={text.connection.sideAttention(option.name)} className="page-side-attention" role="img" />}
            </button>)}
          </div>}
        </div>
        <div className="agent-status-actions">
          {page === "usage" && <button className="button secondary compact" disabled={checking || !connected} onClick={onCheck} type="button">{checking ? text.agentStatus.refreshing : text.agentStatus.refresh}</button>}
          <button aria-label={text.agentStatus.close} className="dialog-close" onClick={onClose} title={text.agentStatus.close} type="button"><Icon name="close" size={14} /></button>
        </div>
      </header>
      <div className="agent-status-body">
        {page === "updates"
          ? <ul className="agent-update-list">{agents.map((agent) => <li className="agent-update-row" key={agent.id}>
            <AgentAvatar agent={agent.id} bitmapSrc={avatars[agent.id]} label={agent.name} presentation={presentations.find((entry) => entry.agent === agent.id)} size={28} />
            <strong className="agent-update-name">{agent.name || AGENT_PRODUCT_NAMES[agent.id]}</strong>
            <AgentInstallationRow agent={agent} grokUpdate={grokUpdate} updates={updates} windows={windows} />
          </li>)}</ul>
          : <AgentHealthPanel agents={agents} avatars={avatars} rpc={rpc} checking={checking} checkingAgents={checkingAgents} connected={connected} health={health} onAction={onAction} onInstall={onInstall} onReread={onReread} presentations={presentations}
            // The open conversation's own reading only where the account's
            // gave none: the two are the same windows, and drawn together
            // they read as the allowance twice.
            extra={(agent) => {
              const reading = health.find((item) => item.id === agent);
              if (liveSession?.agent !== agent || reading?.quotas.length) return null;
              const signIn = reading?.actions.find((action) => action.id === "sign_in");
              return <SessionQuotaStrip agent={liveSession.agent} key={liveSession.id} sessionId={liveSession.id} connected={connected && liveSession.connected} expanded
                omitReason={reading?.quotasUnavailableReason ?? undefined} onSignIn={signIn && (() => onAction(agent, signIn))} />;
            }} />}
      </div>
    </div>
  </div>;
}
