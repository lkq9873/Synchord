import { useEffect, useRef, useState, type FormEvent } from "react";

import type { AgentExtensions } from "./generated/AgentExtensions";
import type { CatalogPlugin } from "./generated/CatalogPlugin";
import type { ExtensionScope } from "./generated/ExtensionScope";
import type { MarketplaceChange } from "./generated/MarketplaceChange";
import type { PluginCatalog } from "./generated/PluginCatalog";
import type { PluginInstallCommand } from "./generated/PluginInstallCommand";
import type { PluginOption } from "./generated/PluginOption";
import type { PluginOptions } from "./generated/PluginOptions";
import { extensionDetail, extensionRefusal } from "./agentdText";
import { AGENT_PRODUCT_NAMES } from "./AgentIdentity";
import { useLocale, useUiText } from "./locale";
import { PluginSettingsForm } from "./PluginSettingsForm";
import { rpcFailure } from "./reviewPresentation";
import { callAgentd } from "./rpc";

/** What an install answered: done, or the command it runs to accept first,
 * or the Agent's notice about where it comes from, to trust first; and the
 * settings the installed plugin declares. */
export interface PluginInstallOutcome {
  done: boolean;
  command?: PluginInstallCommand;
  trustNotice?: string;
  options: PluginOption[];
}

const PAGE = 50;
/** The service shows at most this many at once. */
const MOST = 200;

/** What an Agent's marketplaces offer, searched on the service (catalogs run to
 * thousands). An install is asked about in place, saying what a plugin can run;
 * both it and a marketplace change go through the page's one operation at a time. */
export function PluginCatalogPanel({ inventory, busy, pending, onInstall, onMarketplace, onClose }: {
  inventory: AgentExtensions;
  busy: boolean;
  pending?: string;
  onInstall: (plugin: CatalogPlugin, scope?: ExtensionScope, acceptCommand?: string, acceptTrust?: boolean) => Promise<PluginInstallOutcome>;
  onMarketplace: (change: MarketplaceChange, name: string) => Promise<boolean>;
  onClose: () => void;
}) {
  const copy = useUiText().toolsExtensions;
  const text = copy.plugins;
  const locale = useLocale();
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState("");
  const [marketplace, setMarketplace] = useState("");
  const [limit, setLimit] = useState(PAGE);
  const [revision, setRevision] = useState(0);
  // Refresh asks the Agent again once; searching reuses its listing.
  const refreshNext = useRef(false);
  const [catalog, setCatalog] = useState<PluginCatalog>();
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  const [confirming, setConfirming] = useState<string>();
  const [scope, setScope] = useState<ExtensionScope>();
  const [source, setSource] = useState("");
  const [sourceMissing, setSourceMissing] = useState(false);
  const [removing, setRemoving] = useState<string>();
  // The command an install runs, shown before it runs; accepted by its sha256.
  const [accepting, setAccepting] = useState<{ plugin: CatalogPlugin; scope?: ExtensionScope; command: PluginInstallCommand }>();
  // A plugin from a source its Agent cautions about (Antigravity's third-party and partner ones):
  // the Agent's own notice, shown before anything is installed; accepted with acceptTrust.
  const [trusting, setTrusting] = useState<{ plugin: CatalogPlugin; scope?: ExtensionScope; notice: string }>();
  // An installed plugin's settings being filled in.
  const [settings, setSettings] = useState<{ plugin: CatalogPlugin; options?: PluginOption[]; failure?: string }>();
  const latest = useRef(0);
  useEffect(() => {
    const timer = window.setTimeout(() => { setSearch(query.trim()); setLimit(PAGE); }, 250);
    return () => window.clearTimeout(timer);
  }, [query]);
  const { agent, workspacePath, sessionId } = inventory;
  useEffect(() => {
    const request = ++latest.current;
    const refresh = refreshNext.current;
    refreshNext.current = false;
    setLoading(true);
    setFailed(false);
    callAgentd<PluginCatalog>("agent.plugins.catalog", { agent, workspacePath, sessionId, query: search || undefined, marketplace: marketplace || undefined, limit, refresh })
      .then((data) => { if (latest.current === request) setCatalog(data); }, () => { if (latest.current === request) setFailed(true); })
      .finally(() => { if (latest.current === request) setLoading(false); });
  }, [agent, workspacePath, sessionId, search, marketplace, limit, revision]);
  const reload = () => setRevision((value) => value + 1);
  const scopes = catalog?.installScopes ?? [];
  async function install(plugin: CatalogPlugin, chosen = scopes.length > 0 ? scope ?? scopes[0] : undefined, acceptCommand?: string, acceptTrust?: boolean) {
    if (busy) return;
    setConfirming(undefined);
    setAccepting(undefined);
    setTrusting(undefined);
    const outcome = await onInstall(plugin, chosen, acceptCommand, acceptTrust);
    if (outcome.command) { setAccepting({ plugin, scope: chosen, command: outcome.command }); return; }
    if (outcome.trustNotice) { setTrusting({ plugin, scope: chosen, notice: outcome.trustNotice }); return; }
    if (!outcome.done) return;
    if (outcome.options.length > 0) setSettings({ plugin, options: outcome.options });
    reload();
  }
  async function openSettings(plugin: CatalogPlugin) {
    setSettings({ plugin });
    try {
      const read = await callAgentd<PluginOptions>("agent.plugin.options", { agent, workspacePath, sessionId, plugin: plugin.id });
      setSettings((current) => current?.plugin.id === plugin.id ? { plugin, options: read.options } : current);
    } catch (cause) {
      const { message } = rpcFailure(cause instanceof Error ? cause.message : String(cause));
      setSettings((current) => current?.plugin.id === plugin.id ? { plugin, failure: extensionRefusal(locale, message) ?? message } : current);
    }
  }
  async function addMarketplace(event: FormEvent) {
    event.preventDefault();
    const value = source.trim();
    if (!value) { setSourceMissing(true); return; }
    if (busy) return;
    if (await onMarketplace({ type: "add", source: value }, value)) { setSource(""); reload(); }
  }
  async function removeMarketplace(name: string) {
    setRemoving(undefined);
    if (busy) return;
    if (await onMarketplace({ type: "remove", name }, name)) { if (marketplace === name) setMarketplace(""); reload(); }
  }
  const components = (plugin: CatalogPlugin) => plugin.components.map((part) => text.components[part as keyof typeof text.components] ?? part).join(", ");
  const unread = catalog && catalog.status !== "ready";
  return <section className="plugin-catalog" aria-label={text.title}>
    <div className="plugin-catalog-bar">
      <input type="search" aria-label={text.search} placeholder={text.search} value={query} onChange={(event) => setQuery(event.target.value)} autoFocus />
      {(catalog?.marketplaces.length ?? 0) > 1 && <select aria-label={text.marketplace} value={marketplace} onChange={(event) => { setMarketplace(event.target.value); setLimit(PAGE); }}>
        <option value="">{text.allMarketplaces}</option>
        {catalog!.marketplaces.map((market) => <option key={market.name} value={market.name}>{market.displayName ?? market.name}</option>)}
      </select>}
      <button className="button ghost compact" type="button" disabled={loading} onClick={() => { refreshNext.current = true; reload(); }}>{text.refresh}</button>
      <button className="button ghost compact" type="button" onClick={onClose}>{text.close}</button>
    </div>
    {loading && <p role="status">{text.loading}</p>}
    {!loading && (failed || unread) && <p role="status">{catalog?.detail ? extensionDetail(locale, catalog.detail) : text.failed}</p>}
    {!loading && catalog?.status === "ready" && catalog.detail && <p className="extension-policy">{extensionDetail(locale, catalog.detail)}</p>}
    {catalog?.status === "ready" && <>
      {catalog.plugins.length === 0 && !loading && <p>{text.empty}</p>}
      <ul className="plugin-catalog-list">{catalog.plugins.map((plugin) => <li key={plugin.id}>
        <div className="extension-entry-heading"><strong>{plugin.name}</strong>
          {plugin.version && <small>{plugin.version}</small>}
          <small>{plugin.marketplace}</small>
          {plugin.featured && <span className="extension-state">{text.featured}</span>}
          {plugin.installed && <span className="extension-state">{text.installed}</span>}
        </div>
        {(plugin.category || plugin.developer || plugin.installCount) && <small className="plugin-meta">{[plugin.category, plugin.developer, plugin.installCount ? text.installs.replace("{count}", plugin.installCount.toLocaleString()) : undefined].filter(Boolean).join(" · ")}</small>}
        {plugin.description && <p>{plugin.description}</p>}
        {plugin.components.length > 0 && <p className="plugin-components">{text.brings.replace("{components}", components(plugin))}</p>}
        {settings?.plugin.id === plugin.id && (settings.failure ? <p role="alert">{settings.failure}</p>
          : !settings.options ? <p role="status">{text.loading}</p>
            : settings.options.length === 0 ? <p role="status">{text.noSettings}</p>
              : <PluginSettingsForm agent={agent} workspacePath={workspacePath} sessionId={sessionId} plugin={plugin.id} name={plugin.name} options={settings.options} busy={busy} onClose={() => setSettings(undefined)} />)}
        {trusting?.plugin.id === plugin.id ? <div className="plugin-install-confirm" role="group" aria-label={`${text.trustAndInstall} ${plugin.name}`}>
          <p>{text.trustNotice.replace("{agent}", AGENT_PRODUCT_NAMES[agent])}</p>
          <blockquote className="plugin-trust-notice">{trusting.notice}</blockquote>
          <div className="extension-management-actions">
            <button className="button primary compact" type="button" disabled={busy} onClick={() => void install(plugin, trusting.scope, undefined, true)}>{text.trustAndInstall}</button>
            <button className="button ghost compact" type="button" onClick={() => setTrusting(undefined)}>{copy.mcpAdd.cancel}</button>
          </div>
        </div>
        : accepting?.plugin.id === plugin.id ? <div className="plugin-install-confirm" role="group" aria-label={`${text.runAndInstall} ${plugin.name}`}>
          <p>{accepting.command.changed ? text.commandChanged : accepting.command.kind === "archive" ? text.fetchesWith : text.runsCommand}</p>
          <pre className="plugin-install-command">{accepting.command.command}</pre>
          {accepting.command.archiveUrl && <small className="plugin-meta">{accepting.command.archiveUrl}</small>}
          <div className="extension-management-actions">
            <button className="button danger compact" type="button" disabled={busy} onClick={() => void install(plugin, accepting.scope, accepting.command.sha256)}>{text.runAndInstall}</button>
            <button className="button ghost compact" type="button" onClick={() => setAccepting(undefined)}>{copy.mcpAdd.cancel}</button>
          </div>
        </div>
        : plugin.installed ? (agent === "claude" && settings?.plugin.id !== plugin.id && <div className="extension-management-actions">
          <button className="button ghost compact" type="button" disabled={busy} aria-label={`${text.settings} ${plugin.name}`} onClick={() => void openSettings(plugin)}>{text.settings}</button>
        </div>) : plugin.unavailable ? <p>{text.unavailable}</p> : confirming === plugin.id
          ? <div className="plugin-install-confirm" role="group" aria-label={`${copy.actions.install} ${plugin.name}`}>
            <p>{text.trust}</p>
            {plugin.trustNotice && <><p>{text.trustNotice.replace("{agent}", AGENT_PRODUCT_NAMES[agent])}</p><blockquote className="plugin-trust-notice">{plugin.trustNotice}</blockquote></>}
            {plugin.runsCommand && <><p>{text.runsCommand}</p><pre className="plugin-install-command">{plugin.runsCommand}</pre></>}
            {scopes.length > 1 && <label>{text.scope}<select value={scope ?? scopes[0]} onChange={(event) => setScope(event.target.value as ExtensionScope)}>
              {scopes.map((option) => <option key={option} value={option}>{copy.manageScopes[option]}</option>)}
            </select></label>}
            <div className="extension-management-actions">
              <button className="button primary compact" type="button" disabled={busy} onClick={() => void install(plugin, undefined, undefined, plugin.trustNotice ? true : undefined)}>{plugin.trustNotice ? text.trustAndInstall : copy.actions.install}</button>
              <button className="button ghost compact" type="button" onClick={() => setConfirming(undefined)}>{copy.mcpAdd.cancel}</button>
            </div>
          </div>
          : <div className="extension-management-actions">
            <button className="button secondary compact" type="button" disabled={busy} aria-label={`${copy.actions.install} ${plugin.name}`} onClick={() => { setConfirming(plugin.id); setScope(undefined); }}>{copy.actions.install}</button>
            {pending === `plugin-install:${agent}:${plugin.id}` && <span role="status">{copy.applying}</span>}
          </div>}
      </li>)}</ul>
      <div className="plugin-catalog-count">
        <small>{text.count.replace("{shown}", String(catalog.plugins.length)).replace("{total}", String(catalog.total))}</small>
        {catalog.total > catalog.plugins.length && (limit < MOST
          ? <button className="button ghost compact" type="button" disabled={loading} onClick={() => setLimit((value) => Math.min(value + PAGE, MOST))}>{text.more}</button>
          : <small>{text.narrow}</small>)}
      </div>
    </>}
    {catalog && catalog.status === "ready" && <details className="plugin-marketplaces">
      <summary>{text.marketplaces} ({catalog.marketplaces.length})</summary>
      <ul>{catalog.marketplaces.map((market) => <li key={market.name}>
        <div className="extension-entry-heading"><strong>{market.displayName ?? market.name}</strong>{market.source && <small>{market.source}</small>}</div>
        {market.removable && (removing === market.name
          ? <div className="extension-remove-confirm" role="group" aria-label={`${copy.actions.removeMarketplace} ${market.name}`}>
            <p>{text.removeMarketplace.replace("{name}", market.displayName ?? market.name)}{market.removalUninstalls ? ` ${text.removalUninstalls}` : ""}</p>
            <div className="extension-management-actions">
              <button className="button danger compact" type="button" disabled={busy} onClick={() => void removeMarketplace(market.name)}>{copy.actions.remove}</button>
              <button className="button ghost compact" type="button" onClick={() => setRemoving(undefined)}>{copy.mcpAdd.cancel}</button>
            </div>
          </div>
          : <div className="extension-management-actions"><button className="button secondary compact" type="button" disabled={busy} aria-label={`${copy.actions.removeMarketplace} ${market.name}`} onClick={() => setRemoving(market.name)}>{copy.actions.remove}</button></div>)}
      </li>)}</ul>
      {catalog.addsMarketplaces && <form className="plugin-marketplace-add" onSubmit={(event) => void addMarketplace(event)}>
        <input aria-label={text.source} placeholder={text.source} value={source} onChange={(event) => { setSource(event.target.value); setSourceMissing(false); }} spellCheck={false} />
        <button className="button secondary compact" type="submit" disabled={busy}>{copy.actions.addMarketplace}</button>
        {sourceMissing && <p className="mcp-add-error" role="alert">{text.noSource}</p>}
        {pending === `marketplace:${agent}` && <span role="status">{copy.applying}</span>}
      </form>}
    </details>}
  </section>;
}
