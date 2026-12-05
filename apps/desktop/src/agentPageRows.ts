import { composerMenuEntries, handledByInterface, type DesktopCommandCopy } from "./composerCommands";
import type { AgentKind } from "./generated/AgentKind";
import type { SessionCommand } from "./generated/SessionCommand";

/**
 * Settings → Agent, one page an Agent. Every
 * page is the same skeleton: these groups in this order, a group the Agent has
 * nothing for left out. Which rows an Agent has is read from what it offers --
 * the commands its conversations list, and Synchord's own switches for it --
 * never from a page written for it, so another Agent gets the same skeleton.
 */
export type AgentPageGroup = "own" | "permissions" | "extensions" | "memory" | "import" | "health" | "data" | "synchord";

export const AGENT_PAGE_GROUPS: readonly AgentPageGroup[] = ["own", "permissions", "extensions", "memory", "import", "health", "data", "synchord"];

/**
 * What a row is. One of each an Agent at most, shown in this order inside its
 * group.
 */
export const AGENT_PAGE_KINDS = [
  "own_settings", "experimental", "privacy",
  "permissions", "windows_sandbox",
  "extensions",
  "memory_files", "memories",
  "import",
  "health",
  "purge",
  "conversation_titles", "request_name", "agent_browser",
] as const;
export type AgentPageKind = typeof AGENT_PAGE_KINDS[number];

/**
 * What "Open" does: the command's action, carried out as the conversation
 * carries it out (App's `chooseMenuEntry`), or Synchord's own page.
 */
export type AgentPageOpen =
  | "manage_agent_settings" | "manage_grok_settings" | "manage_experimental_features" | "manage_privacy"
  | "manage_permissions" | "command_rules"
  | "open_extensions"
  | "manage_memory_files" | "memory_files" | "manage_memories"
  | "import_claude_setup" | "import_setup" | "import_grok_claude" | "import_config"
  | "muse_health"
  | "claude_purge";

/**
 * What a row's page reads of the project chosen on the page: a folder it
 * needs, one it reads where one is chosen and goes without otherwise, or
 * none, being the Agent's own or its account's. The project line applies to
 * the first two, and a row that needs one is offered only with a project.
 */
export type AgentPageFolder = "needed" | "optional" | "none";

export interface AgentPageRow {
  kind: AgentPageKind;
  group: AgentPageGroup;
  /** Undefined for a switch drawn on the page itself. */
  open?: AgentPageOpen;
  /** The command that opens the same page in a conversation, without its slash. */
  command?: string;
  folder: AgentPageFolder;
}

/** Each command action that opens a settings page, and the row it makes. */
const BY_ACTION: Partial<Record<AgentPageOpen, { kind: AgentPageKind; group: AgentPageGroup }>> = {
  manage_agent_settings: { kind: "own_settings", group: "own" },
  manage_grok_settings: { kind: "own_settings", group: "own" },
  manage_experimental_features: { kind: "experimental", group: "own" },
  manage_privacy: { kind: "privacy", group: "own" },
  manage_permissions: { kind: "permissions", group: "permissions" },
  command_rules: { kind: "permissions", group: "permissions" },
  open_extensions: { kind: "extensions", group: "extensions" },
  manage_memory_files: { kind: "memory_files", group: "memory" },
  memory_files: { kind: "memory_files", group: "memory" },
  manage_memories: { kind: "memories", group: "memory" },
  import_claude_setup: { kind: "import", group: "import" },
  import_setup: { kind: "import", group: "import" },
  import_grok_claude: { kind: "import", group: "import" },
  import_config: { kind: "import", group: "import" },
  muse_health: { kind: "health", group: "health" },
};

/**
 * Every page opens with none of the Agent's conversations: each is read
 * through the service's `agent.*` twin of its conversation's method, which takes a project folder as said here.
 */
const FOLDER: Record<AgentPageOpen, AgentPageFolder> = {
  // Claude Code's settings resolved for the folder, or its user file alone;
  // where an Agent's own are its alone, none (AGENT_OWN_SETTINGS).
  manage_agent_settings: "optional",
  // Grok Build's user config.toml, and the folder's where one is chosen.
  manage_grok_settings: "optional",
  manage_experimental_features: "none",
  manage_privacy: "none",
  manage_permissions: "needed",
  command_rules: "needed",
  // The Agent's own extensions, and the folder's where one is chosen.
  open_extensions: "optional",
  manage_memory_files: "needed",
  memory_files: "needed",
  // Codex's memory defaults, resolved for the folder where one is chosen.
  manage_memories: "optional",
  import_claude_setup: "needed",
  // Codex finds Claude Code's setup in the home folder, and the folder's where one is chosen.
  import_setup: "optional",
  import_grok_claude: "none",
  import_config: "none",
  muse_health: "optional",
  claude_purge: "needed",
};
/**
 * Whose own settings are the Agent's alone, for no folder: Muse Code's
 * (`agent.museSettings.*`) and Antigravity's global ones (`agent.settings.*`).
 * The one action opens a different page for each Agent that has it.
 */
const AGENT_OWN_SETTINGS: readonly AgentKind[] = ["muse", "antigravity"];

/** What a row's page reads of the chosen project, as App opens it. */
export function rowFolder(agent: AgentKind, open: AgentPageOpen): AgentPageFolder {
  return open === "manage_agent_settings" && AGENT_OWN_SETTINGS.includes(agent) ? "none" : FOLDER[open];
}

/**
 * Synchord's own switches and pages for one Agent each: they exist because
 * Synchord built them for that Agent, so they say whose they are.
 */
const SYNCHORD_ROWS: ReadonlyArray<{ agent: AgentKind; row: AgentPageRow }> = [
  // Codex's Windows sandbox (`agent.codexSandbox.*`): the Windows service's Codex.
  { agent: "codex", row: { kind: "windows_sandbox", group: "permissions", folder: "none" } },
  // Claude Code's records in a project (`agent.claudePurge.*`), also in the project's own dialog.
  { agent: "claude", row: { kind: "purge", group: "data", open: "claude_purge", folder: "needed" } },
  // The two Agents that title none of their conversations (ConversationTitlesCard's TITLED).
  { agent: "codex", row: { kind: "conversation_titles", group: "synchord", folder: "none" } },
  { agent: "muse", row: { kind: "conversation_titles", group: "synchord", folder: "none" } },
  // The name Claude Code's requests go out under (`claudeRequestsAsSynchord`).
  { agent: "claude", row: { kind: "request_name", group: "synchord", folder: "none" } },
  // The browser Synchord starts for Antigravity alone (the host's agentBrowser).
  { agent: "antigravity", row: { kind: "agent_browser", group: "synchord", folder: "none" } },
];

/**
 * An Agent's rows, in the skeleton's order. `commands` are what one of its
 * conversations lists -- the one open, or the last one seen -- and undefined
 * when none has been seen, which leaves only Synchord's own rows and the
 * extensions every Agent has.
 */
export function agentPageRows(agent: AgentKind, commands: readonly SessionCommand[] | undefined, copy: DesktopCommandCopy): AgentPageRow[] {
  const entries = composerMenuEntries({
    agentId: agent,
    commands: (commands ?? []).filter((command) => handledByInterface(agent, command.action)),
    configOptions: [],
    historyAvailable: false,
    copy,
  });
  const rows = new Map<AgentPageKind, AgentPageRow>();
  for (const entry of entries) {
    if (entry.unavailable) continue;
    const open = (entry.command?.action.type ?? entry.action?.type) as AgentPageOpen | undefined;
    const made = open && BY_ACTION[open];
    if (!made || rows.has(made.kind)) continue;
    rows.set(made.kind, { ...made, open, command: entry.name, folder: rowFolder(agent, open) });
  }
  for (const { agent: owner, row } of SYNCHORD_ROWS) {
    if (owner === agent && !rows.has(row.kind)) rows.set(row.kind, row);
  }
  return AGENT_PAGE_KINDS.flatMap((kind) => rows.get(kind) ?? []);
}

/** The rows grouped, the skeleton's groups in order, the empty ones left out. */
export function agentPageGroups(rows: readonly AgentPageRow[]): Array<{ group: AgentPageGroup; rows: AgentPageRow[] }> {
  return AGENT_PAGE_GROUPS.flatMap((group) => {
    const inGroup = rows.filter((row) => row.group === group);
    return inGroup.length ? [{ group, rows: inGroup }] : [];
  });
}
