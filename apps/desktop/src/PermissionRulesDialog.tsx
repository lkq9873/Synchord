import { useCallback, useEffect, useState, type FormEvent, type KeyboardEvent } from "react";

import { extensionRefusal } from "./agentdText";
import type { AgentKind } from "./generated/AgentKind";
import type { ChangePermissionRuleParams } from "./generated/ChangePermissionRuleParams";
import type { CodexPermissionRule } from "./generated/CodexPermissionRule";
import type { PermissionBehavior } from "./generated/PermissionBehavior";
import type { PermissionRuleCheck } from "./generated/PermissionRuleCheck";
import type { PermissionRuleFile } from "./generated/PermissionRuleFile";
import type { PermissionRuleMatch } from "./generated/PermissionRuleMatch";
import type { PermissionRuleScope } from "./generated/PermissionRuleScope";
import type { PermissionRules } from "./generated/PermissionRules";
import type { SessionDirectories } from "./generated/SessionDirectories";
import type { StructuredPermissionRule } from "./generated/StructuredPermissionRule";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { rpcFailure } from "./reviewPresentation";
import { callAgentd, pickWorkspacePath } from "./rpc";
import { serviceMessage } from "./serviceText";
import { pathSide } from "./serviceSides";

const BEHAVIORS: PermissionBehavior[] = ["deny", "ask", "allow"];
const SCOPES: PermissionRuleScope[] = ["local", "project", "user"];
const TABS = ["rules", "folders"] as const;
/** The Agents whose rules the service reads and writes (agent.permissions.*). */
const RULE_AGENTS: readonly AgentKind[] = ["claude", "codex", "antigravity", "grok"];
/** Codex's own word for each decision in a prefix_rule. */
const CODEX_DECISIONS: Record<PermissionBehavior, string> = { allow: "allow", ask: "prompt", deny: "forbidden" };
/** A rule as each Agent writes one, in any language (Claude Code's is the copy's own). */
const PLACEHOLDERS: Partial<Record<AgentKind, string>> = { codex: "git push", antigravity: "command(git diff)", grok: "Bash(git *)" };
const COMMAND_PLACEHOLDER = "git push origin main";

export type PermissionRulesTab = typeof TABS[number];
/** Where a folder is kept: this conversation alone, or a settings file. */
type FolderScope = "session" | PermissionRuleScope;

/** A command's words, as a shell would split them: quoted words kept whole. */
export function commandWords(typed: string): string[] {
  return [...typed.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((match) => match[1] ?? match[2] ?? match[3]);
}

/**
 * The prefix_rule a Codex rule is added as: written whole, as Codex reads it,
 * or made from the words a command starts with and the decision chosen.
 */
export function codexRule(typed: string, behavior: PermissionBehavior): string {
  const text = typed.trim();
  if (/^prefix_rule\s*\(/.test(text)) return text;
  return `prefix_rule(pattern=[${commandWords(text).map((word) => JSON.stringify(word)).join(", ")}], decision="${CODEX_DECISIONS[behavior]}")`;
}

/**
 * `/permissions`: an Agent's own allow, ask and deny rules, as the service
 * reads them from its files, to add and remove.
 *
 * Claude Code's are in its settings files for this workspace -- the person's
 * local ones, the project's shared ones and their own everywhere -- and on a
 * second tab, which `/add-dir` opens, are the folders beyond the workspace it
 * may reach: this conversation's own, and those the settings files name.
 * Codex's are the prefix_rule calls of its .rules files, in each file's own
 * order, one of which is added or removed at a time; a command can be checked
 * against them, now and as it would be once a project waiting for trust is
 * trusted. Antigravity keeps one global list, its own settings, and says why
 * its other two layers hold none; Grok Build's are its config.toml's
 * [permission] rules, the user file's and this folder's, its structured ones
 * among them.
 *
 * agentd writes each Agent's own files and reads them back, so the dialog
 * reads them fresh on opening and shows what agentd read back after every
 * change; it keeps no copy of its own.
 *
 * Another Agent's `/add-dir` (Codex's) opens the folders alone:
 * the conversation's own, through the same `session.directories.*`; it has
 * no settings files of Claude Code's to keep them in.
 */
export function PermissionRulesDialog({ agent = "claude", agentName, workspacePath, sessionId, distro, initialTab = "rules", initialFolder = "", onClose }: {
  /** Whose rules, or another Agent's conversation folders. */
  agent?: AgentKind;
  agentName: string;
  workspacePath: string;
  /** The conversation it was opened from, whose own folders it shows. */
  sessionId?: string;
  /** The WSL distribution the folder picker converts a Windows path for. */
  distro?: string;
  initialTab?: PermissionRulesTab;
  /** A folder to add, as `/add-dir <path>` named it. */
  initialFolder?: string;
  onClose: () => void;
}) {
  const text = useUiText().permissionRules;
  const locale = useLocale();
  const dialogRef = useModalBehavior(true, onClose);
  // Claude Code's settings files hold its rules and its folders alike, a tab each; another
  // Agent's rules and its conversation's folders are apart, each opened by its own command.
  const settingsFiles = agent === "claude";
  const rulesOffered = RULE_AGENTS.includes(agent);
  const [tab, setTab] = useState<PermissionRulesTab>(settingsFiles ? initialTab : rulesOffered && initialTab === "rules" ? "rules" : "folders");
  const readsRules = settingsFiles || tab === "rules";
  const [rules, setRules] = useState<PermissionRules>();
  const [readFailure, setReadFailure] = useState<string>();
  const [failure, setFailure] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [rule, setRule] = useState("");
  const [behavior, setBehavior] = useState<PermissionBehavior>("allow");
  const [scope, setScope] = useState<PermissionRuleScope>();
  const [codexTarget, setCodexTarget] = useState<string>();
  const [command, setCommand] = useState("");
  const [checked, setChecked] = useState<PermissionRuleCheck>();
  const [own, setOwn] = useState<SessionDirectories>();
  const [folder, setFolder] = useState(initialFolder);
  const [folderScope, setFolderScope] = useState<FolderScope>(sessionId ? "session" : "local");
  // agentd's words, unwrapped from the host's `remote RPC error <code>:`, in the reader's language.
  const said = (cause: unknown) => {
    const { message } = rpcFailure(cause instanceof Error ? cause.message : String(cause));
    return extensionRefusal(locale, message) ?? serviceMessage(locale, message);
  };
  const words = (english: string) => serviceMessage(locale, english);

  const read = useCallback(async () => {
    if (readsRules) {
      try {
        setRules(await callAgentd<PermissionRules>("agent.permissions.read", { agent, workspacePath }));
        setReadFailure(undefined);
      } catch (cause) {
        setReadFailure(said(cause));
      }
    }
    if (!sessionId || tab === "rules" && !settingsFiles) return;
    try {
      setOwn(await callAgentd<SessionDirectories>("session.directories.read", { sessionId }));
    } catch (cause) {
      setFailure(said(cause));
    }
    // `said` reads the locale only; the tab of another Agent's page never changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent, workspacePath, sessionId, readsRules, settingsFiles]);
  useEffect(() => { void read(); }, [read]);

  /** One change through agentd; whether it went through. */
  async function run(step: () => Promise<void>) {
    if (busy) return false;
    setBusy(true);
    setFailure(undefined);
    try {
      await step();
      return true;
    } catch (cause) {
      setFailure(said(cause));
      return false;
    } finally {
      setBusy(false);
    }
  }

  const change = (params: Omit<ChangePermissionRuleParams, "agent" | "workspacePath">) => run(async () => {
    setRules(await callAgentd<PermissionRules>("agent.permissions.change", { agent, workspacePath, ...params }));
    setChecked(undefined);
  });

  const changeFolder = (target: FolderScope, directory: string, remove: boolean) => run(async () => {
    if (target === "session") {
      setOwn(await callAgentd<SessionDirectories>("session.directories.change", { sessionId, directory, remove }));
    } else {
      setRules(await callAgentd<PermissionRules>("agent.permissions.directory", { agent: "claude", workspacePath, scope: target, directory, remove }));
    }
  });

  // Where a rule can be added: Claude Code's three files, another Agent's files it can write.
  const writable = settingsFiles ? SCOPES : SCOPES.filter((each) => rules?.files.some((entry) => entry.scope === each && !entry.unreadable));
  const chosenScope = scope && writable.includes(scope) ? scope : writable[0];
  // Codex: one .rules file of the user's or this project's.
  const codexFiles = agent === "codex" ? rules?.files.filter((entry) => entry.codex && !entry.unreadable) ?? [] : [];
  const codexFile = codexFiles.find((entry) => entry.path === codexTarget) ?? codexFiles[0];

  async function add(event: FormEvent) {
    event.preventDefault();
    const value = rule.trim();
    if (!value) { setFailure(text.missing); return; }
    if (agent === "codex") {
      if (!codexFile?.codex) return;
      if (await change({ scope: codexFile.scope, behavior, rule: codexRule(value, behavior), remove: false, codex: { filePath: codexFile.path, revision: codexFile.codex.revision } })) setRule("");
      return;
    }
    if (!chosenScope) return;
    if (await change({ scope: chosenScope, behavior, rule: value, remove: false })) setRule("");
  }

  const removeCodex = (entry: PermissionRuleFile, item: CodexPermissionRule) => entry.codex && void change({
    scope: entry.scope, behavior: item.behavior ?? "deny", rule: item.rule, remove: true, codex: { filePath: entry.path, revision: entry.codex.revision, line: item.line },
  });

  async function check(event: FormEvent) {
    event.preventDefault();
    const argv = commandWords(command.trim());
    if (argv.length === 0) { setFailure(text.codex.commandMissing); return; }
    await run(async () => {
      setChecked(await callAgentd<PermissionRuleCheck>("agent.permissions.check", { agent: "codex", workspacePath, command: argv }));
    });
  }

  async function addFolder(event: FormEvent) {
    event.preventDefault();
    const value = folder.trim();
    if (!value) { setFailure(text.folders.missing); return; }
    if (await changeFolder(folderScope, value, false)) setFolder("");
  }

  async function choose() {
    try {
      // On the conversation's own side, with both services running.
      const picked = await pickWorkspacePath(distro?.trim() || undefined, pathSide(workspacePath));
      if (picked) { setFolder(picked); setFailure(undefined); }
    } catch (cause) {
      setFailure(said(cause));
    }
  }

  function showTab(name: PermissionRulesTab) {
    setTab(name);
    setFailure(undefined);
  }
  function moveTab(event: KeyboardEvent<HTMLDivElement>) {
    const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    event.preventDefault();
    const next = TABS[(TABS.indexOf(tab) + step + TABS.length) % TABS.length];
    showTab(next);
    event.currentTarget.querySelector<HTMLButtonElement>(`#permission-rules-tab-${next}`)?.focus();
  }

  const removeButton = (label: string, onRemove: () => void) => <button aria-label={label} className="button ghost compact permission-rules-remove" disabled={busy} onClick={onRemove} title={label} type="button">×</button>;
  const scopeHint = (each: PermissionRuleScope) => text.agentScopeHints[agent]?.[each] ?? text.scopeHints[each];

  const fileHeader = (entry: PermissionRuleFile) => <>
    <header>
      <h3>{text.scopes[entry.scope]}</h3>
      {/* A layer another Agent keeps no rules in is named by its reason below, not by Claude Code's hint. */}
      {(settingsFiles || entry.exists || !entry.unreadable) && <small>{scopeHint(entry.scope)}</small>}
      <code title={entry.path}>{entry.path}</code>
    </header>
    {/* A layer another Agent keeps no rules in says why where it stands; a file it could not read is left as it is. */}
    {entry.unreadable && (settingsFiles || entry.exists
      ? <p className="permission-rules-note" role="note">{text.unreadable(words(entry.unreadable))}</p>
      : <p className="permission-rules-empty">{words(entry.unreadable)}</p>)}
    {/* Grok Build's folder file before Grok Build trusts the folder. */}
    {!entry.unreadable && entry.applied === false && <p className="permission-rules-note" role="note">{text.notApplied(agentName)}</p>}
  </>;

  /** A structured rule as Grok Build's config.toml writes it. */
  const structured = (item: StructuredPermissionRule) => `{ tool = "${item.tool}"${item.pattern !== undefined ? `, pattern = "${item.pattern}"` : ""} }`;

  const file = (entry: PermissionRuleFile) => {
    const objects = entry.rules ?? [];
    const lists = BEHAVIORS.filter((kind) => entry[kind].length > 0 || objects.some((item) => item.action === kind));
    // Rules Claude Code drops when it reads the file are listed where they
    // are, so they can be removed, and marked as not holding (round 11's F1).
    const dropped = entry.droppedRules ?? [];
    // Keyed by file: the repository root's local settings are a second local file.
    return <section className="permission-rules-file" key={entry.path} aria-label={text.scopes[entry.scope]}>
      {fileHeader(entry)}
      {(entry.scope === "local" || entry.scope === "repository_local") && entry.exists && entry.ignoredByGit === false && <p className="permission-rules-note" role="note">{text.notIgnored}</p>}
      {lists.length === 0 && !entry.unreadable && <p className="permission-rules-empty">{text.none}</p>}
      {lists.map((kind) => <div className="permission-rules-list" key={kind}>
        <span className={`permission-rules-behavior ${kind}`}>{text.behaviors[kind]}</span>
        <ul>
          {entry[kind].map((item) => <li className={dropped.includes(item) ? "is-dropped" : undefined} key={item}>
            <code>{item}</code>
            {dropped.includes(item) && <span className="permission-rules-dropped">{text.dropped}</span>}
            {!entry.unreadable && removeButton(text.remove(item), () => void change({ scope: entry.scope, behavior: kind, rule: item, remove: true }))}
          </li>)}
          {objects.filter((item) => item.action === kind).map((item) => <li key={structured(item)}>
            <code>{structured(item)}</code>
            {!entry.unreadable && removeButton(text.remove(structured(item)), () => void change({ scope: entry.scope, behavior: kind, rule: "", remove: true, structuredRule: item }))}
          </li>)}
        </ul>
      </div>)}
      {lists.some((kind) => entry[kind].some((item) => dropped.includes(item))) && <p className="permission-rules-note" role="note">{text.droppedNote}</p>}
    </section>;
  };

  /** A Codex .rules file: each prefix_rule in the file's order, with its decision and line. */
  const codexRulesFile = (entry: PermissionRuleFile) => {
    const listed = entry.codex?.rules ?? [];
    return <section className="permission-rules-file" key={entry.path} aria-label={`${text.scopes[entry.scope]} · ${entry.path.split(/[\\/]/).pop()}`}>
      {fileHeader(entry)}
      {/* Waiting for the person's trust: said as Codex will apply them, and what checking a command shows. */}
      {entry.codex?.pendingTrustReason && <p className="permission-rules-note" role="note">{words(entry.codex.pendingTrustReason)}</p>}
      {entry.codex?.inactiveReason && <p className="permission-rules-note" role="note">{text.codex.inactive(words(entry.codex.inactiveReason))}</p>}
      {/* A file Codex cannot load, in Codex's own words: while it fails, Codex applies no rule of any file. */}
      {entry.codex?.loadError && <div className="permission-rules-broken" role="note">
        <p className="permission-rules-note">{text.codex.broken}</p>
        <pre>{entry.codex.loadError}</pre>
      </div>}
      {!entry.unreadable && !entry.exists && <p className="permission-rules-empty">{text.codex.noFile}</p>}
      {!entry.unreadable && entry.exists && listed.length === 0 && <p className="permission-rules-empty">{text.none}</p>}
      {listed.length > 0 && <ul className="permission-rules-codex">{listed.map((item) => <li className={entry.codex?.notAppliedReason ? "is-off" : undefined} key={item.line}>
        <span className={`permission-rules-behavior ${item.behavior ?? "computed"}`}>{item.behavior ? text.behaviors[item.behavior] : text.codex.computed}</span>
        <code>{item.rule}</code>
        <small>{entry.codex?.notAppliedReason ? `${text.codex.line(item.line)} · ${text.codex.notInEffect}` : text.codex.line(item.line)}</small>
        {!entry.unreadable && removeButton(text.remove(item.rule), () => removeCodex(entry, item))}
      </li>)}</ul>}
    </section>;
  };

  const matches = (found: PermissionRuleMatch[]) => found.length > 0 && <ul className="permission-rules-matches">{found.map((match, index) => <li key={index}>
    <span className={`permission-rules-behavior ${match.behavior}`}>{text.behaviors[match.behavior]}</span>
    <code>{match.matchedPrefix.join(" ")}</code>
    {match.resolvedProgram && <small>{text.codex.resolved(match.resolvedProgram)}</small>}
    {match.justification && <small>{match.justification}</small>}
  </li>)}</ul>;
  const decision = (found?: PermissionBehavior) => found ? text.behaviors[found] : text.codex.noMatch;

  const codexCheck = <section className="permission-rules-check" aria-labelledby="permission-rules-check-title">
    <h3 id="permission-rules-check-title">{text.codex.checkTitle}</h3>
    <form className="permission-rules-add permission-rules-check-form" onSubmit={(event) => void check(event)}>
      <input aria-label={text.codex.command} onChange={(event) => { setCommand(event.target.value); setChecked(undefined); setFailure(undefined); }} placeholder={COMMAND_PLACEHOLDER} spellCheck={false} value={command} />
      <button className="button secondary compact" disabled={busy || !rules} type="submit">{text.codex.check}</button>
    </form>
    {checked && <div className="permission-rules-check-result" role="status">
      <p><strong>{text.codex.now(decision(checked.behavior))}</strong> <small title={checked.files.join("\n")}>{text.codex.files(checked.files.length)}</small></p>
      {matches(checked.matchedRules)}
      {checked.ifTrusted && <>
        <p><strong>{checked.ifTrusted.error ? text.codex.ifTrustedUnreadable : text.codex.ifTrusted(decision(checked.ifTrusted.behavior))}</strong> <small title={checked.ifTrusted.files.join("\n")}>{text.codex.files(checked.ifTrusted.files.length)}</small></p>
        {checked.ifTrusted.error && <p className="permission-rules-empty">{words(checked.ifTrusted.error)}</p>}
        {matches(checked.ifTrusted.matchedRules)}
      </>}
    </div>}
  </section>;

  const folderList = (folders: string[], onRemove?: (folder: string) => void) => folders.length === 0
    ? <p className="permission-rules-empty">{text.folders.none}</p>
    : <ul className="permission-rules-folders">{folders.map((item) => <li key={item}>
      <code>{item}</code>
      {onRemove && removeButton(text.folders.remove(item), () => onRemove(item))}
    </li>)}</ul>;

  const folders = <>
    <p className="rewind-note">{text.folders.intro(agentName)}</p>
    <form className="permission-rules-add permission-rules-add-folder" onSubmit={(event) => void addFolder(event)}>
      <input aria-label={text.folders.path} onChange={(event) => { setFolder(event.target.value); setFailure(undefined); }} placeholder={text.folders.placeholder} spellCheck={false} value={folder} />
      <button className="button secondary compact" disabled={busy} onClick={() => void choose()} type="button">{text.folders.choose}</button>
      {settingsFiles && <select aria-label={text.folders.for} onChange={(event) => setFolderScope(event.target.value as FolderScope)} value={folderScope}>
        {sessionId && <option value="session">{text.folders.session}</option>}
        {SCOPES.map((option) => <option key={option} value={option}>{text.scopes[option]}</option>)}
      </select>}
      <button className="button primary compact" disabled={busy || (settingsFiles ? !rules : !own)} type="submit">{busy ? text.saving : text.folders.add}</button>
    </form>
    {failure && <p className="permission-rules-error" role="alert">{failure}</p>}
    {settingsFiles && !rules && !readFailure && <p className="rewind-note" role="status">{text.loading}</p>}
    {readFailure && <p role="alert">{text.failed(readFailure)}</p>}
    <div className="permission-rules-files">
      <section className="permission-rules-file" aria-label={text.folders.workspace}>
        <header>
          <h3>{text.folders.workspace}</h3>
          <small>{text.folders.workspaceHint}</small>
        </header>
        {folderList([workspacePath])}
      </section>
      {sessionId && own && <section className="permission-rules-file" aria-label={text.folders.conversation}>
        <header>
          <h3>{text.folders.conversation}</h3>
          <small>{text.folders.conversationHint}</small>
        </header>
        {own.directories.length > 0 && !own.running && <p className="permission-rules-empty">{text.folders.notRunning(agentName)}</p>}
        {/* Codex, Antigravity and Muse Code give a turn its folders as it starts. */}
        {(agent === "codex" || agent === "antigravity" || agent === "muse") && own.running && <p className="permission-rules-empty">{text.folders.nextTurn}</p>}
        {folderList(own.directories, (item) => void changeFolder("session", item, true))}
      </section>}
      {/* A settings file is shown here once it names a folder. */}
      {settingsFiles && rules?.files.filter((entry) => entry.additionalDirectories.length > 0 || entry.unreadable).map((entry) => <section className="permission-rules-file" key={entry.path} aria-label={text.scopes[entry.scope]}>
        {fileHeader(entry)}
        {folderList(entry.additionalDirectories, entry.unreadable ? undefined : (item) => void changeFolder(entry.scope, item, true))}
      </section>)}
    </div>
  </>;

  const codex = agent === "codex";
  const ruleTab = <>
    <p className="rewind-note">{text.intros[agent] ?? text.intro}</p>
    {/* When a change takes effect, as the service measured it (Grok Build's). */}
    {rules?.note && <p className="rewind-note">{words(rules.note)}</p>}
    <form className={`permission-rules-add${codex ? " permission-rules-add-codex" : ""}`} onSubmit={(event) => void add(event)}>
      <input aria-label={text.rule} onChange={(event) => { setRule(event.target.value); setFailure(undefined); }} placeholder={PLACEHOLDERS[agent] ?? text.placeholder} spellCheck={false} value={rule} />
      <select aria-label={text.behavior} onChange={(event) => setBehavior(event.target.value as PermissionBehavior)} value={behavior}>
        {BEHAVIORS.map((kind) => <option key={kind} value={kind}>{codex ? text.codex.decisions[kind] : text.behaviors[kind]}</option>)}
      </select>
      {codex
        ? <select aria-label={text.codex.file} disabled={codexFiles.length === 0} onChange={(event) => setCodexTarget(event.target.value)} value={codexFile?.path ?? ""}>
            {codexFiles.map((entry) => <option key={entry.path} value={entry.path}>{`${text.scopes[entry.scope]} · ${entry.path.split(/[\\/]/).pop()}`}</option>)}
          </select>
        : <select aria-label={text.scope} disabled={writable.length === 0} onChange={(event) => setScope(event.target.value as PermissionRuleScope)} value={chosenScope ?? ""}>
            {writable.map((option) => <option key={option} value={option}>{text.scopes[option]}</option>)}
          </select>}
      <button className="button primary compact" disabled={busy || !rules || (codex ? !codexFile : !chosenScope)} type="submit">{busy ? text.saving : text.add}</button>
    </form>
    <small className="permission-rules-examples">{text.exampleSets[agent] ?? text.examples}</small>
    {/* Nowhere to write: said in place of a button that cannot be pressed. */}
    {rules && (codex ? codexFiles.length === 0 : writable.length === 0) && <p className="permission-rules-empty">{text.nowhere(agentName)}</p>}
    {failure && <p className="permission-rules-error" role="alert">{failure}</p>}
    {!rules && !readFailure && <p className="rewind-note" role="status">{text.loading}</p>}
    {readFailure && <p role="alert">{text.failed(readFailure)}</p>}
    {/* Every file Codex loads carries why none applies, naming the file that fails: said once, above them. */}
    {codex && rules && (() => {
      const off = rules.files.find((each) => each.codex?.notAppliedReason)?.codex?.notAppliedReason;
      return off && <p className="permission-rules-note" role="alert">{words(off)}</p>;
    })()}
    {codex && rules && codexCheck}
    {rules && <div className="permission-rules-files">{rules.files.map(codex ? codexRulesFile : file)}</div>}
  </>;

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="permission-rules-title" aria-modal="true" className="rewind-dialog permission-rules-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="permission-rules-title">{tab === "folders" && !settingsFiles ? text.folders.title(agentName) : codex ? text.codex.title : text.title(agentName)}</h2>
        {settingsFiles && <div className="permission-rules-tabs" role="tablist" onKeyDown={moveTab}>
          {TABS.map((name) => <button aria-selected={tab === name} className="extensions-agent-tab" id={`permission-rules-tab-${name}`} key={name} onClick={() => showTab(name)} role="tab" tabIndex={tab === name ? 0 : -1} type="button">{text.tabs[name]}</button>)}
        </div>}
        {tab === "folders" ? folders : ruleTab}
        <div className="rewind-actions">
          <button className="button primary" onClick={onClose} type="button">{text.close}</button>
        </div>
      </div>
    </div>
  );
}
