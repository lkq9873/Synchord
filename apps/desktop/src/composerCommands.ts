import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionCommandAction } from "./generated/SessionCommandAction";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionGoalAction } from "./generated/SessionGoalAction";
import type { SessionSkill } from "./generated/SessionSkill";

/**
 * What a command does when Synchord answers it itself.
 *
 * Every one of these opens or changes something the desktop already has --
 * the New conversation dialog, the Changes panel, the session title. A TUI
 * command whose purpose has a desktop equivalent runs that equivalent instead
 * of being dropped as "a terminal command", and nothing here is sent to the
 * Agent.
 */
export type ComposerAction =
  | { type: "new_conversation" }
  | { type: "rename" }
  | { type: "show_changes" }
  | { type: "export" }
  | { type: "copy_reply" }
  | { type: "open_extensions" }
  | { type: "open_status" }
  | { type: "open_history" }
  | { type: "presets" }
  /** Another Agent's settings brought into this one: Muse Code's, which has no import of its own. */
  | { type: "import_config" }
  /** Muse Code's AGENTS.md files, in the memory editor. */
  | { type: "memory_files" }
  /** Muse Code's health, read only. */
  | { type: "muse_health" }
  /** Muse Code's feedback to Meta, previewed whole, sent only when confirmed. */
  | { type: "muse_feedback" }
  /**
   * Grok Build's feedback to xAI, previewed whole, sent only when confirmed. It
   * takes the place of Grok's own `/feedback <text>`, which sends at once
   * (measured on 1.0.89).
   */
  | { type: "grok_feedback" }
  /** Codex's command rules (.rules files), whose own `/permissions` is its approval mode. */
  | { type: "command_rules" }
  /** Muse Code's folders for a conversation, which its MSP lists no command for (`session.directories.*`). */
  | { type: "folders" }
  | { type: "set_config"; configId: string; value: string };

export interface ComposerMenuEntry {
  /** Stable across renders: a native name or a skill's catalog identity. */
  key: string;
  group: "commands" | "skills";
  /** Who executes it: the Agent, or Synchord's own interface. */
  origin: "agent" | "synchord";
  name: string;
  aliases: string[];
  description: string;
  inputHint?: string;
  source?: string;
  unavailable?: string;
  command?: SessionCommand;
  action?: ComposerAction;
  skill?: SessionSkill;
}

export interface DesktopCommandCopy {
  newConversation: string;
  rename: string;
  renameHint: string;
  changes: string;
  exportConversation: string;
  copyReply: string;
  extensions: string;
  status: string;
  history: string;
  plan: string;
  /** `/presets`: the person's ten prompts. */
  presets: string;
  /** `/import` for Muse Code: Claude Code's or Codex's settings copied into Muse's own files. */
  importConfig: string;
  /** `/memory` for Muse Code: its AGENTS.md files. */
  memoryMuse: string;
  /** `/doctor` for Muse Code: its health, read only. */
  healthMuse: string;
  feedbackMuse: string;
  /** `/feedback` for Grok Build: its report to xAI, previewed whole first. */
  feedbackGrok: string;
  foldersMuse: string;
  /** `/rules` for Codex: its .rules files' prefix_rule calls, and a command checked against them. */
  rulesCodex: string;
  fullAccess: string;
  /** The same switch, for an Agent whose own CLI has no word for it. */
  fullAccessPlain: string;
}

interface DesktopCommand {
  names: string[];
  description: string;
  action: ComposerAction;
  inputHint?: string;
  /**
   * Takes its names from the Agent's own command of that name: the Agent's
   * would do at once what Synchord shows first (Grok Build's `/feedback`).
   */
  replacesAgent?: boolean;
}

function desktopCommands(input: {
  agentId: string;
  configOptions: SessionConfigOption[];
  historyAvailable: boolean;
  copy: DesktopCommandCopy;
}): DesktopCommand[] {
  const { copy } = input;
  const commands: DesktopCommand[] = [
    // `clear` and `reset` start a fresh conversation in every TUI that has
    // them. Here that is a new Synchord conversation with the same Agent and
    // workspace, so the old one keeps its history instead of being reset.
    { names: ["new", "clear", "reset"], description: copy.newConversation, action: { type: "new_conversation" } },
    { names: ["rename", "title", "name"], description: copy.rename, action: { type: "rename" }, inputHint: copy.renameHint },
    { names: ["diff", "changes"], description: copy.changes, action: { type: "show_changes" } },
    { names: ["export"], description: copy.exportConversation, action: { type: "export" } },
    { names: ["copy"], description: copy.copyReply, action: { type: "copy_reply" } },
    { names: ["extensions", "mcp", "mcps", "plugins", "plugin", "marketplace", "skills"], description: copy.extensions, action: { type: "open_extensions" } },
    { names: ["status", "account", "login", "logout"], description: copy.status, action: { type: "open_status" } },
    // Synchord's own, for every Agent: ten prompts kept on this computer.
    { names: ["presets", "prompts"], description: copy.presets, action: { type: "presets" } },
  ];
  if (input.historyAvailable) commands.push({ names: ["resume", "history", "sessions"], description: copy.history, action: { type: "open_history" } });
  // Muse Code has no import of its own: Synchord copies what it can use (session.museImport).
  if (input.agentId === "muse") commands.push(
    { names: ["import", "migrate"], description: copy.importConfig, action: { type: "import_config" }, inputHint: "[claude|codex]" },
    // Its instruction files and its health, which Muse's own terminal shows and its MSP does not.
    { names: ["memory", "rules"], description: copy.memoryMuse, action: { type: "memory_files" } },
    { names: ["doctor", "troubleshoot"], description: copy.healthMuse, action: { type: "muse_health" } },
    // Its terminal's /feedback, in two steps (session.museFeedback.*).
    { names: ["feedback"], description: copy.feedbackMuse, action: { type: "muse_feedback" }, inputHint: "[note]" },
    // Its folders for this conversation, given to its next turn (review round 14's F7 and F8 fixed on the service).
    { names: ["add-dir"], description: copy.foldersMuse, action: { type: "folders" }, inputHint: "[path]" },
  );
  // Grok Build's own /feedback sends its report to xAI the moment it is typed: here it is written and
  // previewed whole first (session.grokFeedback.*), and only "Send" sends it.
  if (input.agentId === "grok") commands.push({ names: ["feedback"], description: copy.feedbackGrok, action: { type: "grok_feedback" }, inputHint: "[text]", replacesAgent: true });
  // Codex's .rules files: its own /permissions chooses who approves, so the rules page is Synchord's /rules.
  if (input.agentId === "codex") commands.push({ names: ["rules"], description: copy.rulesCodex, action: { type: "command_rules" } });
  // Plan is a mode choice where the Agent reports one: Codex's collaboration
  // mode, Claude Code's permission mode, Grok Build's session mode.
  // Antigravity has no such mode: `/plan` is a command of its own, which its
  // server lists.
  const plan = input.configOptions.find((option) => option.changeBehavior === "live"
    && (option.id === "mode" || option.id === "permission_mode")
    && option.choices.some((choice) => choice.value === "plan"));
  if (plan) commands.push({ names: ["plan"], description: copy.plan, action: { type: "set_config", configId: plan.id, value: "plan" } });
  // Muse Code's own spelling for full access: `muse --yolo` turns approvals
  // and the sandbox off, which Synchord's `full-access` mode does for a
  // conversation (restarting its host when the sandbox changes).
  // Antigravity's desktop server has the same mode under the same id, live
  // between turns, and `yolo` was its CLI route's name for it.
  const fullAccess = (input.agentId === "muse" || input.agentId === "antigravity") && input.configOptions.find((option) => option.id === "permission_mode"
    && option.changeBehavior === "live" && option.choices.some((choice) => choice.value === "full-access"));
  if (fullAccess) commands.push({ names: ["yolo"], description: input.agentId === "muse" ? copy.fullAccess : copy.fullAccessPlain, action: { type: "set_config", configId: fullAccess.id, value: "full-access" } });
  return commands;
}

function namesOf(command: SessionCommand): string[] {
  return [command.name, ...command.aliases].map((name) => name.toLocaleLowerCase());
}

/**
 * Everything the `/` menu can offer this conversation, in one list.
 *
 * Precedence is about who can actually run a name. An Agent command that runs
 * keeps its name; a Synchord action only takes names the Agent does not
 * execute, and replaces an Agent entry that Synchord could only refuse (Claude
 * Code's `/clear` becomes New conversation rather than a dead row). Skills win
 * over Synchord actions for the same reason commands do.
 *
 * Claude Code reports built-in commands, bundled skills and the user's own
 * skills in one catalog; its `builtin` flag decides the group, and the entry
 * keeps its skill identity either way.
 */
/**
 * Whether the interface carries out an Agent command's action. A command the
 * service offers ahead of its page -- one not built yet -- is not listed and
 * not resolved, rather than opening another Agent's page or reaching the
 * service as a prompt it refuses (Antigravity's settings,
 * permission rules and artifact review, Grok Build's settings, doctor and
 * import, until their pages are drawn).
 */
export function handledByInterface(agentId: string, action: SessionCommandAction): boolean {
  switch (action.type) {
    case "review_artifacts":
    case "manage_grok_maintenance":
      return false;
    // Grok Build's config.toml page and its /import-claude preview.
    case "manage_grok_settings":
    case "import_grok_claude":
      return agentId === "grok";
    // Claude Code's settings window, Muse Code's own settings, Antigravity's global settings.
    case "manage_agent_settings":
      return agentId === "claude" || agentId === "muse" || agentId === "antigravity";
    // Claude Code's rules files, Antigravity's global rules and Grok Build's config.toml rules.
    case "manage_permissions":
      return agentId === "claude" || agentId === "antigravity" || agentId === "grok";
    default:
      return true;
  }
}

export function composerMenuEntries(input: {
  agentId: string;
  commands: SessionCommand[];
  configOptions: SessionConfigOption[];
  skills?: SessionSkill[];
  historyAvailable: boolean;
  copy: DesktopCommandCopy;
  /** An Agent command's description in the reader's language. */
  describe?: (description: string) => string;
}): ComposerMenuEntry[] {
  const skills = input.skills ?? [];
  const skillNames = new Set(skills.map((skill) => skill.invocation.name.toLocaleLowerCase()));
  const desktop = desktopCommands(input);
  // Names an action takes from the Agent's own command (DesktopCommand.replacesAgent).
  const replaced = new Set(desktop.filter((command) => command.replacesAgent).flatMap((command) => command.names));
  const runnable = new Set<string>([
    ...skillNames,
    ...input.commands.filter((command) => command.action.type !== "unavailable").flatMap(namesOf),
  ].filter((name) => !replaced.has(name)));
  const synchord = desktop.flatMap((command) => {
    const names = command.names.filter((name) => !runnable.has(name));
    return names.length ? [{ ...command, names }] : [];
  });
  const claimed = new Set(synchord.flatMap((command) => command.names));
  const entries: ComposerMenuEntry[] = [];
  for (const command of input.commands) {
    if (skillNames.has(command.name.toLocaleLowerCase())) continue;
    if (namesOf(command).some((name) => replaced.has(name))) continue;
    if (command.action.type === "unavailable" && namesOf(command).some((name) => claimed.has(name))) continue;
    entries.push({
      key: `command:${command.name}`,
      group: "commands",
      origin: "agent",
      name: command.name,
      aliases: command.aliases,
      description: input.describe?.(command.description) ?? command.description,
      inputHint: command.inputHint,
      unavailable: command.action.type === "unavailable" ? command.action.reason : undefined,
      command,
    });
  }
  for (const command of synchord) {
    entries.push({
      key: `synchord:${command.names[0]}`,
      group: "commands",
      origin: "synchord",
      name: command.names[0],
      aliases: command.names.slice(1),
      description: command.description,
      inputHint: command.inputHint,
      action: command.action,
    });
  }
  for (const skill of skills) {
    entries.push({
      key: `skill:${skill.invocation.reference.id}`,
      group: skill.builtin ? "commands" : "skills",
      origin: "agent",
      name: skill.invocation.name,
      aliases: [],
      description: skill.description,
      inputHint: skill.inputHint ?? undefined,
      source: skill.invocation.source,
      skill,
    });
  }
  return entries;
}

export interface ComposerMenuQuery {
  /** `$` is Codex's own skill marker: it lists skills only. */
  marker: "/" | "$";
  text: string;
}

/** A menu opens for a single leading token and closes at the first space. */
export function composerMenuQuery(prompt: string): ComposerMenuQuery | undefined {
  const match = /^([/$])(\S*)$/.exec(prompt);
  return match ? { marker: match[1] as "/" | "$", text: match[2].toLocaleLowerCase() } : undefined;
}

function rank(entry: ComposerMenuEntry, text: string): number | undefined {
  if (!text) return 0;
  const name = entry.name.toLocaleLowerCase();
  const aliases = entry.aliases.map((alias) => alias.toLocaleLowerCase());
  if (name === text || aliases.includes(text)) return 0;
  if (name.startsWith(text)) return 1;
  if (aliases.some((alias) => alias.startsWith(text))) return 2;
  if (name.includes(text)) return 3;
  if (aliases.some((alias) => alias.includes(text))) return 4;
  if (text.length > 1 && entry.description.toLocaleLowerCase().includes(text)) return 5;
  return undefined;
}

/**
 * The entries for what the user has typed, in display order: commands before
 * skills, then closeness of the match, then runnable before unavailable, then
 * name. Nothing is capped here; the menu scrolls.
 */
export function filterComposerMenu(entries: ComposerMenuEntry[], query: ComposerMenuQuery): ComposerMenuEntry[] {
  return entries
    .filter((entry) => query.marker === "/" || entry.skill !== undefined)
    .flatMap((entry) => {
      const score = rank(entry, query.text);
      return score === undefined ? [] : [{ entry, score }];
    })
    .sort((left, right) => Number(left.entry.group === "skills") - Number(right.entry.group === "skills")
      || left.score - right.score
      || Number(Boolean(left.entry.unavailable)) - Number(Boolean(right.entry.unavailable))
      || left.entry.name.localeCompare(right.entry.name))
    .map(({ entry }) => entry);
}

/** The alias the user's text matched, when it was not the entry's own name. */
export function matchedAlias(entry: ComposerMenuEntry, text: string): string | undefined {
  if (!text || entry.name.toLocaleLowerCase().includes(text)) return undefined;
  return entry.aliases.find((alias) => alias.toLocaleLowerCase().startsWith(text))
    ?? entry.aliases.find((alias) => alias.toLocaleLowerCase().includes(text));
}

/** First sentence, for the one line a row has. The detail pane shows the rest. */
export function entrySummary(description: string): string {
  const flat = description.replace(/\s+/g, " ").trim();
  // A full stop ends the sentence only before a capital or the end, so
  // "(e.g. /loop 5m)" stays whole; CJK stops need no space after them.
  const sentence = /^(.+?(?:[。！？]|[.!?](?=\s+[A-Z]|$)))/.exec(flat)?.[1] ?? flat;
  return sentence.length > 140 ? `${sentence.slice(0, 139).trimEnd()}…` : sentence;
}

/** A hint written as `<value>` needs a value before the command can run. */
/**
 * `/goal`'s argument as the goal action it names: a word Codex's TUI takes
 * (`pause`, `resume`, `clear`), otherwise the objective itself. Nothing names
 * no action; the caller shows the usage.
 */
export function goalAction(argument: string): SessionGoalAction | undefined {
  const text = argument.trim();
  if (!text) return undefined;
  const word = text.toLocaleLowerCase();
  if (word === "pause" || word === "resume" || word === "clear") return { type: word };
  // `/goal edit <objective>` changes the goal in place, as Codex's and Muse
  // Code's own do; `edit` alone says nothing to change it to.
  const edit = /^edit(?:\s+([\s\S]*))?$/i.exec(text);
  if (edit) return edit[1]?.trim() ? { type: "edit", objective: edit[1].trim() } : undefined;
  return { type: "set", objective: text };
}

/**
 * A message that is a shell command for the conversation's folder, as the
 * service reads one (`session::user_shell_command`): `!` and the command;
 * `!` alone is not one.
 */
export function isShellPrompt(prompt: string): boolean {
  return /^!\s*\S/.test(prompt.trimStart());
}

export function requiresArgument(inputHint: string | undefined): boolean {
  const hint = inputHint?.trim() ?? "";
  return hint.startsWith("<") && !/optional/i.test(hint);
}

export interface TypedCommand {
  entry: ComposerMenuEntry;
  argument: string;
}

/**
 * A typed `/name args` that names a command rather than a skill.
 *
 * Skills resolve through their own catalog so the invocation keeps its native
 * identity; this finds Synchord actions and Agent commands only.
 */
export function resolveTypedCommand(prompt: string, entries: ComposerMenuEntry[]): TypedCommand | undefined {
  const match = /^\/([^\s]+)(?:\s+([\s\S]*))?$/.exec(prompt.trim());
  if (!match) return undefined;
  const requested = match[1].toLocaleLowerCase();
  const entry = entries.find((candidate) => !candidate.skill
    && [candidate.name, ...candidate.aliases].some((name) => name.toLocaleLowerCase() === requested));
  return entry ? { entry, argument: match[2]?.trim() ?? "" } : undefined;
}

export interface ResolvedSlashCommand {
  command: SessionCommand;
  argument: string;
}

/** The Agent command a typed `/name args` names, by name or alias. */
export function resolveSlashCommand(input: string, commands: SessionCommand[]): ResolvedSlashCommand | undefined {
  const match = /^\/([^\s]+)(?:\s+([\s\S]*))?$/.exec(input.trim());
  if (!match) return undefined;
  const requested = match[1].toLocaleLowerCase();
  const command = commands.find((candidate) =>
    candidate.name.toLocaleLowerCase() === requested
      || candidate.aliases.some((alias) => alias.toLocaleLowerCase() === requested));
  return command ? { command, argument: match[2]?.trim() ?? "" } : undefined;
}
