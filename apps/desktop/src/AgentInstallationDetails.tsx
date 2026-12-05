import type { AgentUpdates } from "./useAgentUpdates";
import type { AgentUpdateTarget } from "./generated/AgentUpdateTarget";
import { AgentUpdateControl } from "./AgentUpdateControl";
import { GrokUpdateControl } from "./GrokUpdateControl";
import { WINDOWS_INSTALL } from "./windowsInstall";
import type { GrokUpdateControlState } from "./useGrokUpdate";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentPath } from "./generated/AgentPath";
import { Icon } from "./Icon";
import { useUiText } from "./locale";

/** What an Agent is installed as: its program, an ACP adapter, or Antigravity's desktop server. */
export type AgentComponentKind = "cli" | "acp" | "server";

/**
 * How Synchord runs conversations on an Agent's own command-line program
 * (STATUS, "Agents and routes"). Said on the row, so that only Antigravity's
 * separate desktop server reads as a server and the others do not all read
 * alike (Codex's is an app-server too; say it as it is).
 */
export const CLI_ROUTES: Partial<Record<AgentDescriptor["id"], { badge: string; words: string }>> = {
  codex: { badge: "app-server", words: "app-server" },
  claude: { badge: "stream JSON", words: "stream JSON" },
  // Grok Build's ACP is its own program (`grok agent stdio`), not an adapter beside it.
  grok: { badge: "ACP", words: "ACP (agent stdio)" },
  muse: { badge: "MSP", words: "MSP (serve)" },
};

/**
 * The components Agent updates can put on a computer that has none, named
 * `<agent>_<component>`: the Antigravity server from Synchord's own pin, and
 * Codex, Claude Code, Muse Code and Grok Build by their vendors' official
 * install scripts. Grok Build's is its own updater's
 * (`grok.update.*`), so its name is no update target. agentd describes Grok
 * Build with no routes of its own, so its one component is its CLI; only
 * `grok_acp` was listed until 2026-10-14, and a computer without Grok Build
 * was told it was not found instead of offered it. A check of any other
 * missing component finds nothing to install.
 */
export const INSTALLABLE: ReadonlySet<string> = new Set<AgentUpdateTarget | "grok_cli" | "grok_acp">(["antigravity_server", "codex_cli", "claude_cli", "muse_cli", "grok_cli", "grok_acp"]);

export interface InstalledComponent {
  component: AgentComponentKind;
  available: boolean;
  version?: string;
  path?: AgentPath;
}

export function installedComponents(agent: AgentDescriptor): InstalledComponent[] {
  const candidates: InstalledComponent[] = agent.transports?.length
    ? agent.transports.map((transport) => ({
      component: transport.id === "acp" ? "acp" as const : transport.id === "antigravity_server" ? "server" as const : "cli" as const,
      available: transport.available, version: transport.version, path: transport.path,
    }))
    : [{ component: "cli" as const, available: agent.available, version: agent.version, path: agent.path }];
  const seen = new Set<string>();
  const order: Record<AgentComponentKind, number> = { server: 0, cli: 1, acp: 2 };
  return candidates.filter((candidate) => {
    const key = JSON.stringify([candidate.component, candidate.path, candidate.version]);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  }).sort((a, b) => order[a.component] - order[b.component]);
}

/**
 * One Agent's installed components: each version with its update control, and
 * the paths behind a disclosure. The Agent status page shows it inside that
 * Agent's card, beside the account and allowance it describes.
 */
export function AgentInstallationRow({ agent, grokUpdate, updates, windows = false }: {
  agent: AgentDescriptor;
  grokUpdate?: GrokUpdateControlState;
  updates?: AgentUpdates;
  /** The Agents run on Windows itself: the vendor's PowerShell way is the fallback. */
  windows?: boolean;
}) {
  const text = useUiText();
  const copy = text.settings;
  const components = installedComponents(agent);
  const route = CLI_ROUTES[agent.id];
  const own = (component: InstalledComponent) => component.component === "cli" || (component.component === "acp" && agent.id === "grok");
  const label = (component: InstalledComponent) => component.component === "server" ? copy.serverComponent
    : own(component) ? (route ? copy.cliComponentVia(route.words) : copy.cliComponent) : copy.acpComponent;
  // Antigravity's is its desktop's own `language_server`, named as Codex's
  // app-server is ("server" was not its full name).
  const badge = (component: InstalledComponent) => own(component) && route ? `CLI · ${route.badge}`
    : component.component === "server" ? "language server" : component.component.toUpperCase();
  return <div className="agent-installation">
    <div className="agent-installation-components">{components.map((component, index) => {
      const target = `${agent.id}_${component.component}` as AgentUpdateTarget;
      const update = updates?.[target];
      const checkedVersion = (agent.id === "grok" ? grokUpdate?.snapshot : update?.snapshot)?.currentVersion;
      const identity = <div className="agent-component-identity">
        <span className="agent-component-kind" title={label(component)}>{badge(component)}</span>
        <strong className="agent-component-version">{checkedVersion ?? (component.available ? component.version ?? copy.unknownVersion : INSTALLABLE.has(target) ? text.agentUpdate.notInstalled : copy.notFound)}</strong>
      </div>;
      return <div className="agent-installation-component" key={index}>
        {agent.id === "grok" && grokUpdate ? <GrokUpdateControl update={grokUpdate} identity={identity} missing={!component.available && INSTALLABLE.has(target)} fallback={windows ? WINDOWS_INSTALL.grok : undefined} />
          : update ? <AgentUpdateControl update={update} identity={identity} missing={!component.available && INSTALLABLE.has(target)} fallback={windows ? WINDOWS_INSTALL[agent.id] : undefined} /> : identity}
      </div>;
    })}</div>
    {components.some((component) => component.path) && <details className="agent-maintenance-details agent-installation-paths">
      <summary><Icon name="chevron" size={13} />{text.agentMaintenance.paths}</summary>
      <div className="agent-maintenance-detail-body">{components.map((component, index) => component.path && <label key={index}>
        {label(component)}
        <input aria-label={`${agent.name} ${component.component} ${copy.executablePath}`} readOnly value={component.path} onFocus={(event) => event.currentTarget.select()} />
      </label>)}</div>
    </details>}
  </div>;
}
