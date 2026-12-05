import { SessionSkillsPicker, type useSessionSkills } from "./SessionSkills";
import type { SessionSkill } from "./generated/SessionSkill";
import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { AgentAvatar } from "./AgentIdentity";
import { ConversationCommands } from "./ConversationCommands";
import type { AgentPresentationPreference } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentExtensions } from "./generated/AgentExtensions";
import type { AgentKind } from "./generated/AgentKind";
import type { AppSignIn } from "./generated/AppSignIn";
import type { ApplyExtensionActionResponse } from "./generated/ApplyExtensionActionResponse";
import type { ExtensionAction } from "./generated/ExtensionAction";
import type { ExtensionEntry } from "./generated/ExtensionEntry";
import type { ExtensionKind } from "./generated/ExtensionKind";
import type { CatalogPlugin } from "./generated/CatalogPlugin";
import type { ExtensionSection } from "./generated/ExtensionSection";
import type { ExtensionSignInNotification } from "./generated/ExtensionSignInNotification";
import type { ExtensionScope } from "./generated/ExtensionScope";
import type { MarketplaceChange } from "./generated/MarketplaceChange";
import type { McpServerSpec } from "./generated/McpServerSpec";
import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { Icon, type IconName } from "./Icon";
import { AddMcpServerForm } from "./McpServerForm";
import { PluginCatalogPanel, type PluginInstallOutcome } from "./PluginCatalogPanel";
import { PluginFolderInstall } from "./PluginFolderInstall";
import { PluginImport } from "./PluginImport";
import { STILL_REFRESHING, extensionDetail, extensionRefusal } from "./agentdText";
import { rpcFailure } from "./reviewPresentation";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd, listenAgentdNotifications } from "./rpc";
import { useDismissablePopover } from "./useDismissablePopover";

type Reading = { loading: boolean; data?: AgentExtensions; failed?: boolean };

/**
 * A listing the Agent was still refreshing when its answer was due (Codex's
 * plugins fetch their remote catalog when the copy is old): not a failure.
 * Its Agent is read again, alone, every `REREAD_MS` for as long as agentd
 * lets that listing finish (60 s).
 */
const stillRefreshing = (section: ExtensionSection) => section.status === "error" && section.detail === STILL_REFRESHING;
const REREAD_MS = 5000;
const REREADS = 12;
type NoticeAction = ExtensionAction | "add" | "install" | "uninstall" | "addMarketplace" | "removeMarketplace" | "reload" | "import";
/** A sign-in waits for the browser (`waiting`) and then ends as `signedIn`
 * or `notSignedIn`, when agentd says so. */
type OperationNotice = { name: string; action: NoticeAction; status: ApplyExtensionActionResponse["status"] | "failed" | "busy" | "waiting" | "signedIn" | "notSignedIn"; effect?: ApplyExtensionActionResponse["effect"]; signIn?: AppSignIn[]; url?: string; detail?: string };

const KIND_ICONS: Record<ExtensionKind, IconName> = { commands: "slash", commands_and_skills: "slash", skills: "slash", plugins: "puzzle", mcp_servers: "plug", hooks: "hook", apps: "grid" };
/** What a row need not say: being listed, or its switch, says it. */
const QUIET_STATES = new Set(["enabled", "connected", "installed"]);
/** What a row offers at once, because it waits for the person; the rest is behind its menu. */
const INLINE_ACTIONS: readonly ExtensionAction[] = ["sign_in", "trust"];
/** A list this long gets a search box. */
const SEARCH_FROM = 8;
/**
 * The Agents' own words for one place a row comes from: Codex's managed hook
 * sources and its session flags, Claude Code's organization scope and its
 * settings files, Muse Code's bundled skills.
 */
const SCOPE_ALIASES: Record<string, string> = {
  "built-in": "builtin", bundled: "builtin",
  enterprise: "managed", mdm: "managed", cloudRequirements: "managed", cloudManagedConfig: "managed", legacyManagedConfigFile: "managed", legacyManagedConfigMdm: "managed", policySettings: "managed",
  sessionFlags: "flags", flagSettings: "flags",
};

/** A row's less common actions, behind one button. */
function RowMenu({ label, children }: { label: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useDismissablePopover(ref, open, useCallback(() => setOpen(false), []));
  return <div className="extension-menu" ref={ref}>
    <button aria-expanded={open} aria-haspopup="menu" aria-label={label} className="icon-button" onClick={() => setOpen(!open)} title={label} type="button"><Icon name="more" size={15} /></button>
    {open && <div className="extension-menu-list" onClick={() => setOpen(false)} role="menu">{children}</div>}
  </div>;
}

/**
 * A page's last line: what Synchord itself adds to this Agent's
 * conversations and, when asked for, what is behind the list: where it was
 * read from and what a change does.
 */
function PageFoot({ bridges, children }: { bridges?: ReactNode; children: ReactNode }) {
  const copy = useUiText().toolsExtensions;
  const [open, setOpen] = useState(false);
  const id = useId();
  return <footer className="extension-foot">
    {open && <div className="extensions-about" id={id}>{children}</div>}
    <div className="extension-foot-line">
      {bridges}
      <button aria-controls={open ? id : undefined} aria-expanded={open} className="extensions-about-toggle" onClick={() => setOpen(!open)} type="button">{copy.about}</button>
    </div>
  </footer>;
}

/**
 * One kind of extension, as a page: its list, searched when long, each row a
 * name, what it is and a switch, with what waits for the person beside it
 * and everything else behind a menu. `action` is the page's own button
 * (add, browse); `children` is what that opened; `instead` takes the list's
 * place (a catalog), under `title`; `after` follows the list, for what is
 * seldom wanted; `about` and `bridges` are its last line's.
 */
function InventoryPage({ section, disabled, pending, onAction, action, children, instead, title, after, about, bridges, waiting = false }: { section: ExtensionSection; disabled: boolean; pending?: string; onAction: (kind: ExtensionKind, entry: ExtensionEntry, action: ExtensionAction) => void; action?: ReactNode; children?: ReactNode; instead?: ReactNode; title?: string; after?: ReactNode; about?: ReactNode; bridges?: ReactNode; waiting?: boolean }) {
  const copy = useUiText().toolsExtensions;
  const locale = useLocale();
  // Removal takes a server's settings out of the Agent's configuration, and
  // trusting a hook lets the Agent run it unasked, so both are asked about in
  // place first.
  const [confirming, setConfirming] = useState<{ reference: string; action: "remove" | "trust" }>();
  const [query, setQuery] = useState("");
  const scopeName = (scope: string) => copy.manageScopes[scope as keyof typeof copy.manageScopes] ?? scope;
  const entryScope = (scope: string) => copy.entryScopes[(SCOPE_ALIASES[scope] ?? scope) as keyof typeof copy.entryScopes] ?? scope;
  // Plugins and skills leave the machine: removing them is uninstalling.
  const installed = section.kind === "plugins" || section.kind === "skills";
  // What a change does is the same for most rows, so it is said once.
  const effects = [...new Set(section.entries.flatMap((item) => item.management ? [item.management.effect] : []))];
  const switched = (action: ExtensionAction) => action === "enable" || action === "disable";
  // A row without a switch or a menu keeps their places, so the columns stay in line.
  const anySwitch = section.entries.some((item) => item.management?.actions.some(switched));
  const anyMenu = section.entries.some((item) => item.management?.actions.some((action) => !switched(action) && !INLINE_ACTIONS.includes(action)));
  const wanted = query.trim().toLowerCase();
  const entries = wanted ? section.entries.filter((item) => `${item.name}\n${item.description ?? ""}`.toLowerCase().includes(wanted)) : section.entries;
  return <div aria-label={copy.kinds[section.kind]} className={`extension-page ${section.status}`} role="region">
    <div className="extension-toolbar">
      <h3>{title ?? copy.kinds[section.kind]}</h3>
      {!instead && section.entries.length > SEARCH_FROM && <label className="extension-search"><Icon name="search" size={13} /><input aria-label={copy.search} onChange={(event) => setQuery(event.target.value)} placeholder={copy.search} value={query} /></label>}
      {action && <div className="extension-toolbar-actions">{action}</div>}
    </div>
    <p className="extension-kind-note">{copy.kindNotes[section.kind]}</p>
    <div className="extension-page-body">
    {children}
    {instead ?? <>
      {section.detail && <p className="extension-policy">{waiting ? copy.stillRefreshing : extensionDetail(locale, section.detail)}</p>}
      {section.status === "ready" && section.entries.length === 0 && <p className="extension-policy">{copy.empty}</p>}
      {section.issueCount > 0 && <p className="extension-issues">{copy.issues.replace("{count}", String(section.issueCount))}</p>}
      {wanted && entries.length === 0 && <p className="extension-policy">{copy.noMatch}</p>}
      {entries.length > 0 && <ul className="extension-entries">{entries.map((item, index) => {
        const management = item.management;
        const asking = management && confirming?.reference === management.reference && management.actions.includes(confirming.action) ? confirming.action : undefined;
        const label = (action: ExtensionAction) => installed && action === "remove" ? copy.actions.uninstall : copy.actions[action];
        const run = (action: ExtensionAction) => action === "remove" || action === "trust" ? setConfirming({ reference: management!.reference, action }) : onAction(section.kind, item, action);
        // On or off is a switch; it is never both.
        const toggle = management?.actions.find((action) => action === "disable") ?? management?.actions.find((action) => action === "enable");
        const inline = management?.actions.filter((action) => INLINE_ACTIONS.includes(action)) ?? [];
        const more = management?.actions.filter((action) => !switched(action) && !INLINE_ACTIONS.includes(action)) ?? [];
        const quiet = !item.status || QUIET_STATES.has(item.status) || (toggle !== undefined && item.status === "disabled");
        return <li className="extension-entry" key={`${item.name}:${item.scope ?? ""}:${index}`}>
          <div className="extension-entry-main">
            <div className="extension-entry-heading"><strong>{section.kind === "commands" || section.kind === "commands_and_skills" ? `/${item.name.replace(/^\//, "")}` : item.name}</strong>
              {item.version && <small>{item.version}</small>}
              {item.status && !quiet && <span className={`extension-state ${item.status}`}>{copy.states[item.status as keyof typeof copy.states] ?? item.status}</span>}
            </div>
            {item.description && <p title={item.description}>{item.description}</p>}
            {item.failure && <p className="extension-failure">{copy.failures[item.failure]}</p>}
            {item.tools && item.tools.length > 0 && <details className="extension-tools">
              <summary>{copy.toolCount(item.tools.length)}</summary>
              <ul>{item.tools.map((tool) => <li key={tool.name}><code>{tool.name}</code>{tool.description && <span>{tool.description}</span>}</li>)}</ul>
            </details>}
          </div>
          <div className="extension-entry-actions">
            {management && pending === management.reference && <span role="status">{copy.applying}</span>}
            {management && !asking && inline.map((action) => <button aria-label={`${label(action)} ${item.name}`} className="button secondary compact" disabled={disabled} key={action} onClick={() => run(action)} type="button">{label(action)}</button>)}
            {/* Where the row comes from; where its change is written only when the Agent did not say. */}
            {item.scope ? <small>{entryScope(item.scope)}</small> : management && <small>{scopeName(management.scope)}</small>}
            {!asking && <>
              {/* Named for what it switches; it moves once the Agent has answered. */}
              {toggle ? <input aria-label={`${copy.actions.enable} ${item.name}`} checked={toggle === "disable"} className="team-switch" disabled={disabled} onChange={() => run(toggle)} role="switch" title={label(toggle)} type="checkbox" />
                : anySwitch && <span aria-hidden="true" className="extension-slot switch" />}
              {more.length > 0 ? <RowMenu label={copy.more(item.name)}>
                {more.map((action) => <button aria-label={`${label(action)} ${item.name}`} className={action === "remove" ? "extension-remove" : undefined} disabled={disabled} key={action} onClick={() => run(action)} role="menuitem" type="button">{label(action)}</button>)}
              </RowMenu> : anyMenu && <span aria-hidden="true" className="extension-slot menu" />}
            </>}
          </div>
          {management && asking === "remove" && <div className="extension-remove-confirm" role="group" aria-label={`${installed ? copy.actions.uninstall : copy.actions.remove} ${item.name}`}>
            <p>{(installed ? copy.uninstallConfirm : copy.removeConfirm).replace("{name}", item.name).replace("{scope}", scopeName(management.removesFrom ?? management.scope))}</p>
            <div className="extension-management-actions">
              <button className="button danger compact" type="button" disabled={disabled} onClick={() => { setConfirming(undefined); onAction(section.kind, item, "remove"); }}>{installed ? copy.actions.uninstall : copy.actions.remove}</button>
              <button className="button ghost compact" type="button" onClick={() => setConfirming(undefined)}>{copy.mcpAdd.cancel}</button>
            </div>
          </div>}
          {management && asking === "trust" && <div className="extension-remove-confirm" role="group" aria-label={`${copy.actions.trust} ${item.name}`}>
            <p>{copy.trustConfirm.replace("{event}", item.name).replace("{what}", item.description ?? item.name)}</p>
            <div className="extension-management-actions">
              <button className="button primary compact" type="button" disabled={disabled} onClick={() => { setConfirming(undefined); onAction(section.kind, item, "trust"); }}>{copy.actions.trust}</button>
              <button className="button ghost compact" type="button" onClick={() => setConfirming(undefined)}>{copy.mcpAdd.cancel}</button>
            </div>
          </div>}
        </li>;
      })}</ul>}
      {section.truncated && <p className="extension-policy">{copy.truncated}</p>}
      {after}
    </>}
    </div>
    <PageFoot bridges={bridges}>
      {effects.map((effect) => <p key={effect}>{copy.effects[effect]}</p>)}
      {section.source && <p className="extension-source">{copy.source} <code>{section.source}</code></p>}
      {about}
    </PageFoot>
  </div>;
}

/** Listings exist only while this page is open. Each Agent answers separately;
 * one failing CLI does not hide another's inventory. No polling or saved copy. */
export function ToolsExtensionsDialog({ agents, connected, workspacePath, liveSession, skills, onSelectSkill, commandsBusy = false, onRunCommand, onClose, presentations = [], avatars = {}, initialAgent }: {
  agents: AgentDescriptor[];
  /** The Agent whose tab it opens on: one an Agent's settings page opened it for. */
  initialAgent?: AgentKind;
  connected: boolean;
  workspacePath: string;
  liveSession?: { agent: AgentKind; id: string; commands?: SessionCommand[]; configOptions?: SessionConfigOption[] };
  commandsBusy?: boolean;
  skills?: ReturnType<typeof useSessionSkills>;
  onSelectSkill?: (skill: SessionSkill) => void;
  onRunCommand?: (sessionId: string, prompt: string) => void;
  onClose: () => void;
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
}) {
  const copy = useUiText().toolsExtensions;
  const common = useUiText().agentStatus;
  const locale = useLocale();
  const dialogRef = useModalBehavior(true, onClose);
  const [revision, setRevision] = useState(0);
  const [readings, setReadings] = useState<Partial<Record<AgentKind, Reading>>>({});
  const [pending, setPending] = useState<string>();
  const [notices, setNotices] = useState<Partial<Record<AgentKind, OperationNotice>>>({});
  const [adding, setAdding] = useState<AgentKind>();
  const [browsing, setBrowsing] = useState<AgentKind>();
  const [selected, setSelected] = useState<AgentKind | undefined>(initialAgent);
  /** The page each Agent's panel shows, once the person chose one. */
  const [pages, setPages] = useState<Partial<Record<AgentKind, string>>>({});
  const applying = useRef(false);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const signature = agents.map(({ id, available }) => `${id}:${available}`).join("|");
  const liveId = liveSession?.id;
  const liveAgent = liveSession?.agent;
  const context = JSON.stringify([connected, workspacePath, signature, liveId, liveAgent]);
  const currentContext = useRef(context);
  currentContext.current = context;
  // Which inventory a sign-in's end is read into: this page's, as it is now.
  const identity = useRef({ workspacePath, liveAgent, liveId });
  identity.current = { workspacePath, liveAgent, liveId };
  useEffect(() => {
    if (!connected) return;
    let stop: (() => void) | undefined;
    let gone = false;
    void listenAgentdNotifications((event) => {
      if (event.method !== "agent.extension.signIn") return;
      const ended = event.params as ExtensionSignInNotification;
      const { workspacePath: path, liveAgent: agent, liveId: id } = identity.current;
      if (ended.workspacePath !== path) return;
      setNotices((current) => {
        const notice = current[ended.agent];
        return notice?.status === "waiting" && notice.name === ended.name
          ? { ...current, [ended.agent]: { ...notice, status: ended.success ? "signedIn" : "notSignedIn" } }
          : current;
      });
      const sessionId = agent === ended.agent ? id : undefined;
      void callAgentd<AgentExtensions>("agent.extensions", { agent: ended.agent, workspacePath: path, sessionId }).then((data) => {
        if (mounted.current && identity.current.workspacePath === path) setReadings((current) => ({ ...current, [ended.agent]: { loading: false, data } }));
      }, () => undefined);
    }).then((unlisten) => { if (gone) unlisten(); else stop = unlisten; }, () => undefined);
    return () => { gone = true; stop?.(); };
  }, [connected]);
  // An Agent with a listing still refreshing is read again, alone, until it
  // has finished or agentd's time for it is up; a refresh or another
  // workspace starts the count again.
  const rereads = useRef<Partial<Record<AgentKind, number>>>({});
  useEffect(() => { rereads.current = {}; }, [revision, workspacePath]);
  useEffect(() => {
    const timers: number[] = [];
    for (const [agent, reading] of Object.entries(readings) as [AgentKind, Reading | undefined][]) {
      if (!reading?.data?.sections.some(stillRefreshing) || (rereads.current[agent] ?? 0) >= REREADS) continue;
      timers.push(window.setTimeout(() => {
        rereads.current[agent] = (rereads.current[agent] ?? 0) + 1;
        const { workspacePath: path, liveAgent: live, liveId: id } = identity.current;
        void callAgentd<AgentExtensions>("agent.extensions", { agent, workspacePath: path, sessionId: live === agent ? id : undefined }).then((data) => {
          if (mounted.current && identity.current.workspacePath === path) setReadings((current) => ({ ...current, [agent]: { loading: false, data } }));
        }, () => undefined);
      }, REREAD_MS));
    }
    return () => { for (const timer of timers) window.clearTimeout(timer); };
  }, [readings]);
  // StrictMode may replay an effect. Reuse its in-flight requests, but a new
  // workspace, refresh or reopened page always gets a new read.
  const requests = useRef(new Map<string, Promise<AgentExtensions>>());
  useEffect(() => {
    let cancelled = false;
    setReadings({});
    setNotices({});
    setAdding(undefined);
    setBrowsing(undefined);
    if (!connected || !workspacePath) { requests.current.clear(); return; }
    const activeKeys = new Set<string>();
    for (const item of signature.split("|").filter(Boolean)) {
      const [id, available] = item.split(":") as [AgentKind, string];
      if (available !== "true") continue;
      const sessionId = liveAgent === id ? liveId : undefined;
      const key = JSON.stringify([revision, id, workspacePath, sessionId]);
      activeKeys.add(key);
      let request = requests.current.get(key);
      if (!request) {
        request = callAgentd<AgentExtensions>("agent.extensions", { agent: id, workspacePath, sessionId });
        requests.current.set(key, request);
      }
      setReadings((current) => ({ ...current, [id]: { loading: true } }));
      void request.then((data) => {
        if (!cancelled) setReadings((current) => ({ ...current, [id]: { loading: false, data } }));
      }, () => {
        if (!cancelled) setReadings((current) => ({ ...current, [id]: { loading: false, failed: true } }));
      });
    }
    for (const key of requests.current.keys()) if (!activeKeys.has(key)) requests.current.delete(key);
    return () => { cancelled = true; };
  }, [connected, workspacePath, signature, liveAgent, liveId, revision]);
  const loading = Object.values(readings).some((reading) => reading?.loading);
  /** One change at a time, for the exact inventory it was offered in; the
   * answer's fresh inventory replaces the shown one. `true` once the Agent took it. */
  async function operate(inventory: AgentExtensions, name: string, action: OperationNotice["action"], reference: string, request: () => Promise<ApplyExtensionActionResponse>) {
    if (applying.current || loading || !connected) return false;
    if (inventory.workspacePath !== workspacePath || inventory.sessionId !== (liveAgent === inventory.agent ? liveId : undefined)) return false;
    const expectedContext = context;
    const stillHere = () => mounted.current && currentContext.current === expectedContext;
    applying.current = true;
    setPending(reference);
    setNotices((current) => ({ ...current, [inventory.agent]: undefined }));
    try {
      const response = await request();
      if (!stillHere()) return false;
      if (response.inventory.agent !== inventory.agent || response.inventory.workspacePath !== inventory.workspacePath || response.inventory.sessionId !== inventory.sessionId) throw new Error("Mismatched extension inventory");
      setReadings((current) => ({ ...current, [inventory.agent]: { loading: false, data: response.inventory } }));
      // Nothing was installed: the command it would run is shown first.
      if (response.commandToAccept) return true;
      setNotices((current) => ({ ...current, [inventory.agent]: { name, action, status: response.status, effect: response.effect, signIn: response.signInNeeded } }));
      if (response.authorizationUrl) {
        // The Agent waits for the browser. An https address leaves the app
        // for the user's browser; either stays here to open again.
        window.open(response.authorizationUrl, "_blank", "noopener");
        setNotices((current) => ({ ...current, [inventory.agent]: { name, action, status: "waiting", effect: response.effect, url: response.authorizationUrl } }));
      }
      if (liveAgent === inventory.agent) skills?.refresh();
      return true;
    } catch (error) {
      if (!stillHere()) return false;
      const busy = error instanceof Error && error.message.includes("active turns and background tasks");
      // The host hands agentd's words on as `remote RPC error <code>: <words>`.
      const detail = error instanceof Error ? extensionRefusal(locale, rpcFailure(error.message).message) : undefined;
      setNotices((current) => ({ ...current, [inventory.agent]: { name, action, status: busy ? "busy" : "failed", detail } }));
      // A timeout or refused acknowledgement may follow a completed native write.
      // Read the state once, without retrying the mutation or guessing a toggle.
      try {
        const data = await callAgentd<AgentExtensions>("agent.extensions", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId });
        if (stillHere()) setReadings((current) => ({ ...current, [inventory.agent]: { loading: false, data } }));
      } catch {
        if (stillHere()) setReadings((current) => ({ ...current, [inventory.agent]: { loading: false, failed: true } }));
      }
      if (stillHere() && liveAgent === inventory.agent) skills?.refresh();
      return false;
    } finally {
      applying.current = false;
      if (mounted.current) setPending(undefined);
    }
  }
  function apply(inventory: AgentExtensions, kind: ExtensionKind, entry: ExtensionEntry, action: ExtensionAction) {
    const management = entry.management;
    if (!management) return;
    const notice = (kind === "plugins" || kind === "skills") && action === "remove" ? "uninstall" : action;
    void operate(inventory, entry.name, notice, management.reference, () => callAgentd<ApplyExtensionActionResponse>("agent.extension.apply", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId, kind, reference: management.reference, action }));
  }
  /** Installs, with the sha256 of a command the person accepted when there
   * is one; answers the command to accept first, or the settings to fill in. */
  async function installPlugin(inventory: AgentExtensions, plugin: CatalogPlugin, scope?: ExtensionScope, acceptCommand?: string, acceptTrust?: boolean): Promise<PluginInstallOutcome> {
    let answer: ApplyExtensionActionResponse | undefined;
    const done = await operate(inventory, plugin.name, "install", `plugin-install:${inventory.agent}:${plugin.id}`, async () => {
      answer = await callAgentd<ApplyExtensionActionResponse>("agent.plugin.install", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId, plugin: plugin.id, scope, acceptCommand, ...(acceptTrust ? { acceptTrust } : {}) });
      return answer;
    });
    return { done: done && !answer?.commandToAccept && !answer?.trustNotice, command: answer?.commandToAccept, trustNotice: answer?.trustNotice, options: answer?.options ?? [] };
  }
  function importPlugins(inventory: AgentExtensions, source: string) {
    return operate(inventory, copy.kinds.plugins, "import", `plugin-import:${inventory.agent}`, () => callAgentd<ApplyExtensionActionResponse>("agent.plugin.import", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId, source }));
  }
  function installFolder(inventory: AgentExtensions, folder: string) {
    const name = folder.replace(/[\\/]+$/, "").split(/[\\/]/).at(-1) || folder;
    return operate(inventory, name, "install", `plugin-folder:${inventory.agent}`, () => callAgentd<ApplyExtensionActionResponse>("agent.plugin.installFolder", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId, folder }));
  }
  function reloadPlugins(inventory: AgentExtensions) {
    return operate(inventory, copy.kinds.plugins, "reload", `plugins-reload:${inventory.agent}`, () => callAgentd<ApplyExtensionActionResponse>("agent.plugins.reload", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId }));
  }
  function changeMarketplace(inventory: AgentExtensions, change: MarketplaceChange, name: string) {
    return operate(inventory, name, change.type === "add" ? "addMarketplace" : "removeMarketplace", `marketplace:${inventory.agent}`, () => callAgentd<ApplyExtensionActionResponse>("agent.plugin.marketplace", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId, change }));
  }
  async function addMcp(inventory: AgentExtensions, name: string, server: McpServerSpec, scope: ExtensionScope) {
    if (!inventory.mcpAdd) return;
    const added = await operate(inventory, name, "add", `mcp-add:${inventory.agent}`, () => callAgentd<ApplyExtensionActionResponse>("agent.mcp.add", { agent: inventory.agent, workspacePath: inventory.workspacePath, sessionId: inventory.sessionId, name, server, scope }));
    if (added && mounted.current) setAdding(undefined);
  }
  // One Agent at a time: the one this conversation is with, else the first installed.
  const shown = agents.find((agent) => agent.id === selected) ?? agents.find((agent) => agent.id === liveAgent) ?? agents.find((agent) => agent.available) ?? agents[0];
  const readingOf = (agent: AgentDescriptor) => {
    const candidate = connected ? readings[agent.id] : undefined;
    return candidate?.data && (candidate.data.workspacePath !== workspacePath || candidate.data.sessionId !== (liveAgent === agent.id ? liveId : undefined)) ? undefined : candidate;
  };
  function moveTab(event: KeyboardEvent<HTMLDivElement>) {
    const step = event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 0;
    if (!step || !shown) return;
    event.preventDefault();
    const next = agents[(agents.indexOf(shown) + step + agents.length) % agents.length];
    setSelected(next.id);
    event.currentTarget.querySelector<HTMLButtonElement>(`#extensions-tab-${next.id}`)?.focus();
  }
  return <div className="dialog-backdrop" onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
    <div className="agent-status-dialog tools-extensions-dialog" role="dialog" aria-modal="true" aria-label={copy.title} ref={dialogRef} tabIndex={-1}>
      <header><h2>{copy.title}</h2>
        <div className="agent-status-actions">
          <button aria-label={loading ? common.refreshing : common.refresh} className="icon-button" disabled={loading || !!pending || !connected || !workspacePath} onClick={() => { setRevision((value) => value + 1); skills?.refresh(); }} title={loading ? common.refreshing : common.refresh} type="button"><Icon name="reload" size={16} /></button>
          <button aria-label={common.close} className="dialog-close" onClick={onClose} title={common.close} type="button"><Icon name="close" size={14} /></button>
        </div>
      </header>
      {/* A settings page: the Agents and, under them, what the shown one has, on
          the left; one kind at a time on the right. Each Agent's panel holds
          its own list of kinds, which the layout places in the left column. */}
      <div className="extensions-layout">
        <div className="extensions-agents">
          <div className="extensions-nav-label" id="extensions-agents-label">{copy.agents}</div>
          <div className="extensions-agent-tabs" role="tablist" aria-labelledby="extensions-agents-label" aria-orientation="vertical" onKeyDown={moveTab}>{agents.map((agent) => {
          const reading = readingOf(agent);
          const state = !agent.available ? copy.notInstalled : reading?.loading ? common.refreshing : reading?.failed ? copy.error : undefined;
          const tone = !agent.available ? "absent" : reading?.failed ? "failed" : "";
          return <button aria-controls={`extensions-panel-${agent.id}`} aria-selected={agent.id === shown?.id} className={`extensions-agent-tab ${tone}`} id={`extensions-tab-${agent.id}`} key={agent.id} onClick={() => setSelected(agent.id)} role="tab" tabIndex={agent.id === shown?.id ? 0 : -1} type="button">
            <AgentAvatar agent={agent.id} label={agent.name} size={20} presentation={presentations.find((entry) => entry.agent === agent.id)} bitmapSrc={avatars[agent.id]} />
            <span>{agent.name}</span>
            {/* The space keeps the state a separate word when read aloud. */}
            {state && <>{" "}<small>{state}</small></>}
          </button>;
        })}</div>
        </div>
        {agents.map((agent) => {
          const reading = readingOf(agent);
          const notice = connected ? notices[agent.id] : undefined;
          const inventory = reading?.data;
          const live = connected && liveSession?.agent === agent.id ? liveSession : undefined;
          const conversation = live && (onRunCommand || (skills && onSelectSkill));
          const kinds: Array<{ id: string; icon: IconName; label: string; count?: string; failed?: boolean }> = [
            ...(inventory?.sections ?? []).map((section) => ({ id: section.kind as string, icon: KIND_ICONS[section.kind], label: copy.kinds[section.kind], count: section.status === "ready" ? `${section.entries.length}${section.truncated ? "+" : ""}` : stillRefreshing(section) ? copy.refreshingList : copy[section.status], failed: section.status === "error" && !stillRefreshing(section) })),
            ...(conversation ? [{ id: "conversation", icon: "message" as IconName, label: copy.thisConversation }] : []),
          ];
          // The first kind is shown unless another was chosen. While the listing is
          // still being read nothing is, so that page does not change under the reader.
          const page = kinds.find((kind) => kind.id === pages[agent.id])?.id ?? (reading?.loading && !inventory ? undefined : kinds[0]?.id);
          const section = inventory?.sections.find((candidate) => candidate.kind === page);
          const disabled = loading || !!pending || (commandsBusy && liveAgent === agent.id);
          const bridges = inventory && (inventory.browserBridge || inventory.windowsBridge) ? <div className="synchord-extension">
            {inventory.browserBridge && <span><Icon name="globe" size={14} />{copy.browserBridge}</span>}
            {inventory.windowsBridge && <span><Icon name="window" size={14} />{copy.windowsBridge}</span>}
          </div> : undefined;
          const about = <>
            <p className="extensions-workspace"><span>{copy.workspace}</span> <code>{workspacePath || copy.noWorkspace}</code></p>
            <p>{copy.description}</p>
            {inventory?.sessionId && <p>{copy.conversation}</p>}
            {agent.available && onRunCommand && !live && <p>{copy.openConversation}</p>}
            {inventory?.browserBridge && <p>{copy.browserDetail}</p>}
            {inventory?.windowsBridge && <p>{copy.windowsDetail}</p>}
            {agent.id === "claude" && inventory && <p>{copy.claudeMcp}</p>}
            <p>{copy.readNote}</p>
          </>;
          return <section aria-labelledby={`extensions-tab-${agent.id}`} className="extensions-agent-panel" hidden={agent.id !== shown?.id} id={`extensions-panel-${agent.id}`} key={agent.id} role="tabpanel">
            {kinds.length > 0 && <div aria-labelledby={`extensions-kinds-${agent.id}`} className="extensions-kinds" role="group">
              <div className="extensions-nav-label" id={`extensions-kinds-${agent.id}`}>{agent.name}</div>
              {kinds.map((kind) => <button aria-current={kind.id === page ? "true" : undefined} className={kind.failed ? "extensions-kind failed" : "extensions-kind"} key={kind.id} onClick={() => setPages((current) => ({ ...current, [agent.id]: kind.id }))} type="button">
                <Icon name={kind.icon} size={14} /><span>{kind.label}</span>{kind.count !== undefined && <>{" "}<small>{kind.count}</small></>}
              </button>)}
            </div>}
            <div className="agent-status-body extension-pane">
              {!connected && <p role="status">{copy.disconnected}</p>}
              {/* Nothing is read without a folder: said here, not only under About. */}
              {connected && agent.available && !workspacePath && <p role="status">{copy.noWorkspaceHint}</p>}
              {!agent.available && <p className="extension-policy">{copy.notInstalledHint}</p>}
              {reading?.loading && !inventory && <p className="extension-policy">{common.refreshing}</p>}
              {reading?.failed && <p role="status">{copy.failed}</p>}
              {notice && <div className={`extension-operation ${notice.status}`} role={notice.status === "failed" || notice.status === "busy" || notice.status === "notSignedIn" ? "alert" : "status"}>
                <p><strong>{copy.actions[notice.action]} {notice.name}</strong> · {notice.detail ?? copy.results[notice.status]}</p>
                {notice.effect && notice.status !== "waiting" && notice.status !== "signedIn" && notice.status !== "notSignedIn" && <p>{copy.effects[notice.effect]}</p>}
                {notice.status === "signedIn" && notice.effect === "configuration" && <p>{copy.signedInElsewhere}</p>}
                {notice.url && notice.status === "waiting" && <p><a href={notice.url} rel="noreferrer" target="_blank">{copy.openSignIn}</a></p>}
                {notice.signIn && notice.signIn.length > 0 && <div className="extension-app-sign-in">
                  <p>{copy.plugins.signIn}</p>
                  <ul>{notice.signIn.map((app) => <li key={app.name}><span>{app.name}</span>{app.url && <a className="button secondary compact" href={app.url} rel="noreferrer" target="_blank">{copy.plugins.connect}</a>}</li>)}</ul>
                </div>}
              </div>}
              {page === "conversation" && live && <div aria-label={copy.thisConversation} className="extension-page" role="region">
                <div className="extension-toolbar"><h3>{copy.thisConversation}</h3></div>
                <div className="extension-page-body">
                  {onRunCommand && <ConversationCommands key={live.id} sessionId={live.id} commands={live.commands ?? []} configOptions={live.configOptions ?? []} busy={commandsBusy || !!pending} onRun={onRunCommand} />}
                  {skills && onSelectSkill && <SessionSkillsPicker {...skills} onSelect={onSelectSkill} />}
                </div>
                <PageFoot bridges={bridges}>{about}</PageFoot>
              </div>}
              {inventory && section && (() => {
                const support = section.kind === "mcp_servers" ? inventory.mcpAdd : undefined;
                // Only a whole listing says a name is free.
                const listed = section.status === "ready" && !section.truncated ? section.entries.map((entry) => entry.name) : undefined;
                const catalog = section.kind === "plugins" && inventory.pluginCatalog;
                const browsingHere = catalog && browsing === agent.id;
                return <InventoryPage key={section.kind} section={section} disabled={disabled} pending={pending} about={about} bridges={bridges} title={browsingHere ? copy.plugins.title : undefined} onAction={(kind, entry, action) => apply(inventory, kind, entry, action)}
                  waiting={stillRefreshing(section) && (rereads.current[agent.id] ?? 0) < REREADS}
                  action={<>
                    {catalog && !browsingHere && <button className="button primary compact extension-add" type="button" disabled={disabled} onClick={() => setBrowsing(agent.id)}><Icon name="plus" size={13} />{copy.plugins.browse}</button>}
                    {support && adding !== agent.id && <button className="button primary compact extension-add" type="button" disabled={disabled} onClick={() => setAdding(agent.id)}><Icon name="plus" size={13} />{copy.mcpAdd.open}</button>}
                  </>}
                  instead={browsingHere ? <PluginCatalogPanel inventory={inventory} busy={disabled} pending={pending} onInstall={(plugin, scope, accept, trust) => installPlugin(inventory, plugin, scope, accept, trust)} onMarketplace={(change, name) => changeMarketplace(inventory, change, name)} onClose={() => setBrowsing(undefined)} /> : undefined}
                  after={section.kind === "plugins" && <>
                    {inventory.agent === "claude" && inventory.sessionId && <div className="plugin-reload">
                      <button className="button secondary compact" type="button" disabled={disabled} onClick={() => void reloadPlugins(inventory)}>{copy.plugins.reload}</button>
                      <small>{copy.plugins.reloadNote}</small>
                      {pending === `plugins-reload:${agent.id}` && <span role="status">{copy.applying}</span>}
                    </div>}
                    {inventory.pluginFolder && <PluginFolderInstall busy={disabled} pending={pending === `plugin-folder:${agent.id}`} onInstall={(folder) => installFolder(inventory, folder)} />}
                    {(inventory.pluginImportSources?.length ?? 0) > 0 && <PluginImport agentName={agent.name} busy={disabled} pending={pending === `plugin-import:${agent.id}`} sources={inventory.pluginImportSources ?? []} onImport={(source) => importPlugins(inventory, source)} />}
                  </>}>
                  {support && adding === agent.id && <AddMcpServerForm support={support} listed={listed} blocked={!listed && agent.id !== "claude"} busy={disabled} pending={pending === `mcp-add:${agent.id}`} onAdd={(name, server, scope) => void addMcp(inventory, name, server, scope)} onCancel={() => setAdding(undefined)} />}
                </InventoryPage>;
              })()}
              {!section && page !== "conversation" && <PageFoot bridges={bridges}>{about}</PageFoot>}
            </div>
          </section>;
        })}
      </div>
    </div>
  </div>;
}
