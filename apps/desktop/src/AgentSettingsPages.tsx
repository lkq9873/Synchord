import { useId, type ReactNode } from "react";

import { AgentAvatar } from "./AgentIdentity";
import { healthLabel } from "./AgentHealthPanel";
import { authMethodLabel, quotaWindowLabel, shorterWindowsFirst } from "./agentdText";
import { agentPageGroups, type AgentPageKind, type AgentPageOpen, type AgentPageRow } from "./agentPageRows";
import { ClaudeNameRow } from "./ClaudeNameChoice";
import { CodexSandboxRow } from "./CodexSandboxCard";
import { ConversationTitleRow } from "./ConversationTitlesCard";
import type { AgentBrowserSetting } from "./desktopHostContract";
import type { AgentPresentationPreference } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";
import type { AgentKind } from "./generated/AgentKind";
import type { SessionCommand } from "./generated/SessionCommand";
import type { UserSettings } from "./generated/UserSettings";
import { Icon } from "./Icon";
import { InfoTip } from "./InfoTip";
import { useLocale, useUiText } from "./locale";
import { quotaUsedPercent } from "./quotaReadings";

/** A project the page's per-project rows read and write, by its identity. */
export interface ProjectChoice { id: string; path: string; name: string }

/**
 * The conversation open in the window: the Agent pages begin with its
 * project, and its commands are its Agent's as they are now.
 */
export interface OpenConversation { agent: AgentKind; workspaceRoot: string; workspacePath: string; commands?: readonly SessionCommand[] }

/** The two pages of the corner's menu an Agent's head leads to. */
export type AgentStatusPage = "usage" | "updates";

/**
 * One row of an Agent's page: what it is and what it is for, why it cannot
 * be used now when it cannot, and on the right the command that opens the
 * same page in a conversation and the row's own control.
 */
export function AgentPageRowView({ kind, title, detail, why, command, control, children }: {
  /** The row's kind, for an Agent page's; All Agents' own rows name theirs. */
  kind: AgentPageKind | "windows_tool" | "rescan";
  title: string;
  detail?: ReactNode;
  why?: string;
  /** Without its slash. */
  command?: string;
  control?: ReactNode;
  children?: ReactNode;
}) {
  const copy = useUiText().agentPages;
  return <li className={`agent-page-row${why ? " is-unavailable" : ""}`} data-kind={kind}>
    <div className="agent-page-row-text">
      <strong>{title}</strong>
      {detail && <span className="agent-page-row-detail">{detail}</span>}
      {why && <span className="agent-page-row-why">{why}</span>}
      {children}
    </div>
    {(command || control) && <div className="agent-page-row-control">
      {command && <code className="agent-page-command" title={copy.sameCommand(`/${command}`)}>/{command}</code>}
      {control}
    </div>}
  </li>;
}

/** Antigravity's browser, which Synchord starts for it alone; the host keeps the switch. */
function AgentBrowserRow({ setting, onChange }: { setting?: AgentBrowserSetting; onChange: (visible: boolean) => void }) {
  const text = useUiText();
  const copy = text.customization;
  const titleId = useId();
  // Unread yet: neither offered nor refused.
  const why = setting && !setting.available ? text.agentPages.noBrowser : undefined;
  return <li className={`agent-page-row${why ? " is-unavailable" : ""}`} data-kind="agent_browser">
    <div className="agent-page-row-text">
      <strong id={titleId}>{copy.agentBrowserVisible}</strong>
      <span className="agent-page-row-detail">{copy.agentBrowserHelp}<InfoTip>{copy.agentBrowserMore}</InfoTip></span>
      {why && <span className="agent-page-row-why">{why}</span>}
    </div>
    <div className="agent-page-row-control">
      <input aria-labelledby={titleId} checked={Boolean(setting?.visible)} disabled={!setting?.available} onChange={(event) => onChange(event.target.checked)} type="checkbox" />
    </div>
  </li>;
}

/**
 * The account in a line, as Usage and accounts reads it: the kind of
 * account and plan, its state, and the shortest window's share used. Unread
 * until that page, or a conversation, has read it.
 */
function useAccountLine(health: AgentHealth | undefined): string {
  const text = useUiText();
  const locale = useLocale();
  if (!health) return text.account.notRead;
  const plan = [health.authMethod && authMethodLabel(locale, health.authMethod), health.subscription].filter(Boolean).join(" · ");
  const shortest = shorterWindowsFirst(health.quotas).find((quota) => quotaUsedPercent(quota) !== undefined);
  const used = shortest && `${quotaWindowLabel(locale, shortest.label)} ${text.account.used.replace("{percent}", String(quotaUsedPercent(shortest)))}`;
  return [plan, healthLabel(health, text.account), used].filter(Boolean).join(" · ");
}

/**
 * Settings → Agent → one Agent: its head --
 * version and account in a line each, leading to the corner menu's pages
 * rather than a copy of them -- the project its per-project rows use, then
 * its rows in the skeleton's groups. Every row opens with none of its
 * conversations open; one that needs a project, only with one. Showing it,
 * its order and its look are All Agents', kept in that one place.
 */
export function AgentPage({ agent, presentation, avatar, hiddenInAll, connected, health, rows, commandsKnown, projects, project, onProject, settings, onUpdateSettings, windowsService, agentBrowser, onAgentBrowser, onOpen, onStatusPage, onShowAll }: {
  agent: AgentDescriptor;
  presentation?: AgentPresentationPreference;
  avatar?: string;
  /** Hidden in All Agents: still reachable here, and said so. */
  hiddenInAll: boolean;
  connected: boolean;
  health?: AgentHealth;
  rows: readonly AgentPageRow[];
  /** One of its conversations has listed its commands, now or before. */
  commandsKnown: boolean;
  projects: readonly ProjectChoice[];
  project?: string;
  onProject: (id: string) => void;
  settings: UserSettings;
  onUpdateSettings: (settings: UserSettings) => Promise<void>;
  windowsService: boolean;
  agentBrowser?: AgentBrowserSetting;
  onAgentBrowser: (visible: boolean) => void;
  onOpen: (open: AgentPageOpen, workspacePath?: string) => void;
  onStatusPage: (page: AgentStatusPage) => void;
  onShowAll: () => void;
}) {
  const text = useUiText();
  const copy = text.agentPages;
  const id = useId();
  const account = useAccountLine(health);
  const name = agent.name;
  const alias = presentation?.alias.trim();
  const groups = agentPageGroups(agent.available ? rows : []);
  const chosen = projects.find((each) => each.id === project);
  // The Agent's own sections first; those the chosen project reaches together in one framed block
  // under the project line.
  const ownGroups = groups.filter((group) => group.rows.every((row) => row.folder === "none"));
  const projectGroups = groups.filter((group) => group.rows.some((row) => row.folder !== "none"));

  function groupView(group: (typeof groups)[number]) {
    return <section aria-labelledby={`${id}-${group.group}`} className="agent-page-group" key={group.group}>
      <h4 id={`${id}-${group.group}`}>{copy.groups[group.group]}</h4>
      <ul className="agent-page-rows">{group.rows.map(rowView)}</ul>
    </section>;
  }

  /** Why a row cannot open now, said beside it; undefined when it can. */
  const why = (row: AgentPageRow): string | undefined => row.folder === "needed" && !chosen ? copy.needsProject : undefined;

  function rowView(row: AgentPageRow) {
    switch (row.kind) {
      case "windows_sandbox": return <CodexSandboxRow key={row.kind} windowsService={windowsService} />;
      case "conversation_titles": return <ConversationTitleRow agent={agent} connected={connected} key={row.kind} onUpdateSettings={onUpdateSettings} settings={settings} />;
      case "request_name": return <ClaudeNameRow connected={connected} key={row.kind} onUpdateSettings={onUpdateSettings} settings={settings} />;
      case "agent_browser": return <AgentBrowserRow key={row.kind} onChange={onAgentBrowser} setting={agentBrowser} />;
      default: {
        const open = row.open;
        const reason = connected ? why(row) : undefined;
        const title = copy.titles[row.kind];
        return <AgentPageRowView command={row.command} detail={copy.details[row.kind]} key={row.kind} kind={row.kind} title={typeof title === "function" ? title(name) : title} why={reason}
          control={open && <button className="button secondary compact" disabled={!connected || Boolean(reason)} onClick={() => onOpen(open, chosen?.path)} type="button">{copy.open}</button>} />;
      }
    }
  }

  return <div className="settings-dialog-body agent-page">
    {!connected && <div className="connection-notice" role="status">{text.settings.offlineAgents}</div>}
    <header className="agent-page-head">
      <AgentAvatar agent={agent.id} bitmapSrc={avatar} label={alias || name} presentation={presentation} size={40} />
      <div className="agent-page-id">
        <h3>{alias || name}</h3>
        <small>{alias ? `${name} · ` : ""}{agent.available ? [agent.version ? copy.version(agent.version) : text.settings.installed, agent.path].filter(Boolean).join(" · ") : text.settings.notFound}</small>
        {!agent.available && agent.discovery && <small className="agent-row-diagnosis">{text.settings.notFoundDetail(agent.discovery.command, agent.discovery.pathOverride, agent.discovery.searchedPath.length)}</small>}
      </div>
      <button className="button ghost compact agent-page-link" onClick={() => onStatusPage("updates")} type="button">{text.agentStatus.updates.title}<Icon name="chevron" size={12} /></button>
    </header>
    {agent.available && <div className="agent-page-account">
      <span>{account}</span>
      <button className="button ghost compact agent-page-link" onClick={() => onStatusPage("usage")} type="button">{text.agentStatus.usage.title}<Icon name="chevron" size={12} /></button>
    </div>}
    {hiddenInAll && <p className="agent-page-note">{copy.hidden}<button className="button ghost compact agent-page-link" onClick={onShowAll} type="button">{copy.all}<Icon name="chevron" size={12} /></button></p>}
    {!agent.available && <p className="settings-explainer">{copy.missing(name)}</p>}
    {agent.available && !commandsKnown && <p className="settings-explainer">{copy.unknownCommands(name)}</p>}
    {ownGroups.map(groupView)}
    {projectGroups.length > 0 && <div className="agent-page-project-block">
      <div className="agent-page-project">
        <label htmlFor={`${id}-project`}>{copy.project}</label>
        {projects.length > 0
          ? <select id={`${id}-project`} onChange={(event) => onProject(event.target.value)} value={chosen?.id ?? ""}>
            {projects.map((each) => <option key={each.id} value={each.id}>{each.name}</option>)}
          </select>
          : <span id={`${id}-project`}>{copy.noProject}</span>}
        <small>{copy.projectHelp}</small>
      </div>
      {projectGroups.map(groupView)}
    </div>}
  </div>;
}
