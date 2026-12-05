import { useState } from "react";

import { useUiText } from "./locale";

/** Where an Agent's plugin import can copy from: Antigravity's `agy plugin import <claude|gemini>`. */
const SOURCE_NAMES: Record<string, string> = { claude: "Claude Code", gemini: "Gemini CLI" };

/**
 * Plugins copied from another Agent's install (Antigravity 2.34's
 * `agy plugin import`, a-market): one button for each source the Agent
 * names, asked about in place first, saying what a plugin can run, as an
 * install is. What was copied is read back by the service before it says so.
 */
export function PluginImport({ agentName, sources, busy, pending, onImport }: {
  agentName: string;
  sources: readonly string[];
  busy: boolean;
  pending: boolean;
  onImport: (source: string) => Promise<boolean>;
}) {
  const copy = useUiText().toolsExtensions;
  const text = copy.plugins;
  const [asking, setAsking] = useState<string>();
  if (sources.length === 0) return null;
  const nameOf = (source: string) => SOURCE_NAMES[source] ?? source;
  return <div className="plugin-folder plugin-import" role="group" aria-label={text.importTitle}>
    <span>{text.importTitle}</span>
    <div className="extension-management-actions">
      {sources.map((source) => <button className="button secondary compact" disabled={busy || asking !== undefined} key={source} onClick={() => setAsking(source)} type="button">
        {text.importFrom.replace("{source}", nameOf(source))}
      </button>)}
    </div>
    {asking !== undefined && <div className="plugin-install-confirm" role="group" aria-label={text.importFrom.replace("{source}", nameOf(asking))}>
      <p>{text.importAbout.replace("{source}", nameOf(asking)).replace("{agent}", agentName)}</p>
      <p>{text.trust}</p>
      <div className="extension-management-actions">
        <button className="button primary compact" type="button" disabled={busy} onClick={() => { const source = asking; setAsking(undefined); void onImport(source); }}>{text.importConfirm}</button>
        <button className="button ghost compact" type="button" onClick={() => setAsking(undefined)}>{copy.mcpAdd.cancel}</button>
      </div>
    </div>}
    {pending && <span role="status">{copy.applying}</span>}
  </div>;
}
