import { useState } from "react";

import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";

import type { AgentBuiltinTools } from "./generated/AgentBuiltinTools";
import type { AgentKind } from "./generated/AgentKind";
import type { CodexWebSearchMode } from "./generated/CodexWebSearchMode";
import type { MuseSandboxNetwork } from "./generated/MuseSandboxNetwork";
import type { SessionToolRestrictions } from "./generated/SessionToolRestrictions";
import type { UiText } from "./i18n";

/**
 * The Agents whose service takes tool limits as a conversation is created
 * (`session_tool_restrictions.rs`). Antigravity's language server has no
 * list of its tools to give or take.
 */
export type ToolLimitAgent = "codex" | "claude" | "grok" | "muse";
export const TOOL_LIMIT_AGENTS: readonly ToolLimitAgent[] = ["codex", "claude", "grok", "muse"];
export const takesToolLimits = (agent: AgentKind): agent is ToolLimitAgent => (TOOL_LIMIT_AGENTS as readonly AgentKind[]).includes(agent);

/**
 * Claude Code's built-in tools, as Claude Code 2.1.329 reports them in its
 * `system/init` under Synchord's launch (`--tools default`,
 * `--permission-prompt-tool stdio`; measured on 2026-11-23 with a loopback
 * model and an isolated home, the review's round-10 probe): neither the
 * service nor a conversation passes them on yet. A name it does not know is
 * dropped from `--tools` without a word (TodoWrite, LSP), and Glob and Grep,
 * not among its defaults in this version, are left out here as well, so a
 * limit only takes away. Ordered as a person meets them, not alphabetically.
 */
export const CLAUDE_BUILTIN_TOOLS = [
  "Read", "Edit", "Write", "Bash", "WebFetch", "WebSearch", "Task", "Skill", "AskUserQuestion", "NotebookEdit",
  "EnterPlanMode", "ExitPlanMode", "Monitor", "TaskStop", "ToolSearch", "SendMessage", "ListAgents", "Workflow",
  "ReportFindings", "EnterWorktree", "ExitWorktree", "ScheduleWakeup", "CronCreate", "CronList", "CronDelete",
] as const;
export type ClaudeBuiltinTool = typeof CLAUDE_BUILTIN_TOOLS[number];

/**
 * Claude Code's built-in tools as its installed version reports them, which
 * the service measures once a version (`agent.list`'s `builtinTools`): the
 * known ones in the order above, a new one after them, one this version
 * lacks left out. Without a measured list (another service, Claude Code not
 * installed, or not measured, which `unavailable` says) the list above.
 */
export function claudeToolList(measured: AgentBuiltinTools | undefined): readonly string[] {
  const reported = measured?.tools ?? [];
  if (reported.length === 0) return CLAUDE_BUILTIN_TOOLS;
  const known: readonly string[] = CLAUDE_BUILTIN_TOOLS;
  return [...known.filter((tool) => reported.includes(tool)), ...reported.filter((tool, index) => !known.includes(tool) && reported.indexOf(tool) === index)];
}

const CODEX_SEARCH: readonly CodexWebSearchMode[] = ["disabled", "cached", "live"];
const MUSE_NETWORK: readonly MuseSandboxNetwork[] = ["restricted", "proxy-only", "enabled"];
/** Muse Code's switches, each taking one of its tools away when off. */
const MUSE_SWITCHES = ["disableWebTools", "disableRequestUserInput"] as const;
/**
 * What an earlier Muse Code or Antigravity conversation may have been
 * started without, and keeps: file writes and commands. Offered until
 * 2026-11-29, since a conversation that writes files cannot be held to
 * running nothing, the files being run by others.
 */
const EARLIER_LIMITS = ["disableWrite", "disableShell"] as const;
/**
 * The permission mode each Agent starts in without a sandbox. The service
 * refuses Codex's cached search and Muse Code's sandbox network with it, and
 * with no mode named at all, which it takes as that Agent's default
 * (`validate_create`). Their first-listed mode, the default, is this one.
 */
const UNSANDBOXED: Partial<Record<AgentKind, string>> = { codex: "agent-full-access", muse: "full-access" };

/** Whether a conversation created with this mode (none where none is named) starts in a sandbox. */
export function startsSandboxed(agent: AgentKind, mode: string | undefined): boolean {
  return Boolean(mode) && mode !== UNSANDBOXED[agent];
}

/** Codex's cached search and Muse Code's sandbox network: the limits a sandbox is needed for. */
export function needsSandbox(limits: SessionToolRestrictions | undefined): boolean {
  return limits?.webSearchMode === "cached" || limits?.sandboxNetwork !== undefined;
}

type Text = UiText["toolLimits"];

/** How many of an Agent's tools are limited, as its row, its button and a conversation's mark say. */
export function toolLimitCount(agent: AgentKind, limits: SessionToolRestrictions | undefined, claudeTools: readonly string[] = CLAUDE_BUILTIN_TOOLS): number {
  if (!limits) return 0;
  if (agent === "codex") return limits.webSearchMode ? 1 : 0;
  if (agent === "grok") return limits.disableSubagents ? 1 : 0;
  if (agent === "claude") {
    const allowed = limits.allowTools;
    return (allowed ? claudeTools.filter((tool) => !allowed.includes(tool)).length : 0) + (limits.disallowTools?.length ?? 0);
  }
  return [...MUSE_SWITCHES, ...EARLIER_LIMITS].filter((key) => limits[key]).length + (limits.sandboxNetwork ? 1 : 0);
}

/** Which of an Agent's tools are limited, in a few words each. */
export function toolLimitWords(agent: AgentKind, limits: SessionToolRestrictions | undefined, text: Text, claudeTools: readonly string[] = CLAUDE_BUILTIN_TOOLS): string[] {
  if (!limits) return [];
  const words: string[] = [];
  if (agent === "codex" && limits.webSearchMode) words.push(text.searchWord(text.codexSearch[limits.webSearchMode]));
  if (agent === "grok" && limits.disableSubagents) words.push(text.noSubagents);
  if (agent === "claude") {
    const given = limits.allowTools;
    if (given) {
      const allowed = claudeTools.filter((tool) => given.includes(tool));
      const withheld = claudeTools.filter((tool) => !given.includes(tool));
      // Whichever list is the shorter says it.
      words.push(allowed.length === 0 ? text.noBuiltins
        : allowed.length <= withheld.length ? text.only(allowed.join(text.joiner)) : text.without(withheld.join(text.joiner)));
    }
    if (limits.disallowTools?.length) words.push(text.denied(limits.disallowTools.join(text.joiner)));
  }
  if (agent === "muse" && limits.disableWebTools) words.push(text.noWeb);
  if (limits.disableWrite) words.push(text.noWrite);
  if (limits.disableShell) words.push(text.noShell);
  if (agent === "muse" && limits.disableRequestUserInput) words.push(text.noAsk);
  if (agent === "muse" && limits.sandboxNetwork) words.push(text.networkWord(text.museNetwork[limits.sandboxNetwork]));
  return words;
}

/** The names written in the deny field: separated by commas or spaces, each once. */
export function deniedNames(written: string): string[] {
  return [...new Set(written.split(/[\s,，、]+/).filter(Boolean))];
}

/**
 * What the service takes for a denied name (`valid_name` with wildcards):
 * letters, digits, `_ - . : *`, not leading `-`, at most 128 characters, at
 * most 64 names. A permission rule's `Bash(git:*)` is not one of them.
 */
export function deniedNamesValid(names: readonly string[]): boolean {
  return names.length <= 64 && names.every((name) => /^[A-Za-z0-9_.:*][A-Za-z0-9_.:*-]{0,127}$/.test(name));
}

/**
 * The limits as the service is sent them: what is set, and nothing where all
 * is available. An empty `allowTools` stays: it takes every built-in away.
 */
function settled(limits: SessionToolRestrictions): SessionToolRestrictions | undefined {
  const kept = Object.fromEntries(Object.entries(limits).filter(([, value]) => value !== undefined && value !== false));
  return Object.keys(kept).length > 0 ? kept as SessionToolRestrictions : undefined;
}

/**
 * Which tools a new conversation's Agent may use: opened from the "Limit…" row beside the Agent
 * in the Agent menu, it draws only what that Agent's service takes, and
 * holds back in place what the service would refuse. Settled once the
 * conversation starts; the next one starts with all of them again.
 */
export function ToolLimitsDialog({ agent, agentName, claudeTools = CLAUDE_BUILTIN_TOOLS, claudeToolsUnmeasured, initial, sandboxed, modeName, onClose, onUse }: {
  agent: ToolLimitAgent;
  agentName: string;
  /** Claude Code's built-in tools, as its installed version reports them (claudeToolList). */
  claudeTools?: readonly string[];
  /** Why its version's own list was not measured, when the list is Synchord's own. */
  claudeToolsUnmeasured?: boolean;
  initial?: SessionToolRestrictions;
  /** Whether the conversation would start in a sandboxed permission mode. */
  sandboxed: boolean;
  /** The mode it would start in, in the reader's language, for why a choice needs another. */
  modeName: string;
  onClose: () => void;
  /** The limits chosen; none where everything is available. */
  onUse: (limits: SessionToolRestrictions | undefined) => void;
}) {
  const text = useUiText().toolLimits;
  const common = useUiText().common;
  const dialogRef = useModalBehavior(true, onClose);
  const [limits, setLimits] = useState<SessionToolRestrictions>(() => ({ ...initial }));
  const [allowed, setAllowed] = useState<ReadonlySet<string>>(() => new Set(initial?.allowTools ?? claudeTools));
  const [denied, setDenied] = useState(() => initial?.disallowTools?.join(", ") ?? "");
  const deniedList = deniedNames(denied);
  const deniedValid = deniedNamesValid(deniedList);
  const chosen: SessionToolRestrictions = agent === "claude" ? {
    ...(claudeTools.some((tool) => !allowed.has(tool)) ? { allowTools: claudeTools.filter((tool) => allowed.has(tool)) } : {}),
    ...(deniedList.length > 0 ? { disallowTools: deniedList } : {}),
  } : limits;
  const refused = !sandboxed && needsSandbox(chosen);
  // A tool new in the installed version has no words of Synchord's yet: its name says it.
  const toolAbout = (tool: string): string | undefined => (text.claudeTools as Readonly<Record<string, string | undefined>>)[tool];
  const set = (change: SessionToolRestrictions) => setLimits((current) => ({ ...current, ...change }));
  const sandboxNote = (words: string) => <p className="tool-limits-note" role="note">{words}</p>;
  const toggle = (name: string, about: string | undefined, on: boolean, change: (on: boolean) => void) =>
    <label className="tool-limits-switch" key={name}>
      <span><strong>{name}</strong>{about && <small>{about}</small>}</span>
      <input checked={on} className="team-switch" onChange={(event) => change(event.target.checked)} role="switch" type="checkbox" />
    </label>;
  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="tool-limits-title" aria-modal="true" className={`approval-dialog tool-limits-dialog${agent === "claude" ? " tool-limits-wide" : ""}`} ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="tool-limits-title">{text.title(agentName)}</h2>
        <p>{text.body}</p>
        {agent === "codex" && <div className="tool-limits-field">
          <label htmlFor="tool-limits-search">{text.webSearch}</label>
          <select id="tool-limits-search" onChange={(event) => set({ webSearchMode: (event.target.value || undefined) as CodexWebSearchMode | undefined })} value={limits.webSearchMode ?? ""}>
            <option value="">{text.codexSearch.default}</option>
            {CODEX_SEARCH.map((mode) => <option disabled={mode === "cached" && !sandboxed} key={mode} value={mode}>{text.codexSearch[mode]}</option>)}
          </select>
          <small>{text.codexSearchAbout[limits.webSearchMode ?? "default"]}</small>
          {!sandboxed && sandboxNote(text.cachedNeedsSandbox(modeName))}
        </div>}
        {agent === "claude" && <>
          <fieldset className="tool-limits-tools">
            <legend>{text.builtins}</legend>
            <p className="tool-limits-about">{text.builtinsAbout}{claudeToolsUnmeasured ? ` ${text.builtinsUnmeasured}` : ""}</p>
            <div className="tool-limits-grid">
              {claudeTools.map((tool) => <label key={tool} title={toolAbout(tool)}>
                <input checked={allowed.has(tool)} onChange={(event) => setAllowed((current) => {
                  const next = new Set(current);
                  if (event.target.checked) next.add(tool); else next.delete(tool);
                  return next;
                })} type="checkbox" />
                <span><strong>{tool}</strong>{toolAbout(tool) && <small>{toolAbout(tool)}</small>}</span>
              </label>)}
            </div>
          </fieldset>
          <div className="tool-limits-field">
            <label htmlFor="tool-limits-denied">{text.deny}</label>
            <input aria-invalid={!deniedValid || undefined} id="tool-limits-denied" onChange={(event) => setDenied(event.target.value)} placeholder="mcp__*" spellCheck={false} value={denied} />
            {deniedValid ? <small>{text.denyAbout}</small> : <p className="tool-limits-error" role="alert">{text.denyInvalid}</p>}
          </div>
        </>}
        {agent === "grok" && <div className="tool-limits-switches">
          {toggle(text.subagents, text.subagentsAbout, !limits.disableSubagents, (on) => set({ disableSubagents: !on }))}
        </div>}
        {agent === "muse" && <>
          <div className="tool-limits-switches">
            {toggle(text.museWeb, undefined, !limits.disableWebTools, (on) => set({ disableWebTools: !on }))}
            {toggle(text.museAsk, text.museAskAbout, !limits.disableRequestUserInput, (on) => set({ disableRequestUserInput: !on }))}
          </div>
          <div className="tool-limits-field">
            <label htmlFor="tool-limits-network">{text.network}</label>
            {/* Held back without a sandbox; one chosen before the mode changed can still be taken back. */}
            <select disabled={!sandboxed && !limits.sandboxNetwork} id="tool-limits-network" onChange={(event) => set({ sandboxNetwork: (event.target.value || undefined) as MuseSandboxNetwork | undefined })} value={limits.sandboxNetwork ?? ""}>
              <option value="">{text.museNetwork.default}</option>
              {MUSE_NETWORK.map((mode) => <option disabled={!sandboxed} key={mode} value={mode}>{text.museNetwork[mode]}</option>)}
            </select>
            <small>{text.networkAbout}</small>
            {!sandboxed && sandboxNote(text.networkNeedsSandbox(modeName))}
          </div>
        </>}
        <div className="approval-actions">
          <button className="button primary" disabled={!deniedValid || refused} onClick={() => onUse(settled(chosen))} type="button">{text.use}</button>
          <button className="button ghost" onClick={onClose} type="button">{common.cancel}</button>
        </div>
      </div>
    </div>
  );
}
