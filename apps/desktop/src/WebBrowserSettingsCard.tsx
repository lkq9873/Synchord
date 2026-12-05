import { useEffect, useRef, useState } from "react";

import { useUiText } from "./locale";
import { changeWebBrowserSettings, useWebBrowserSettings } from "./webBrowserSettings";

/**
 * The built-in browser's settings (from Claude
 * desktop's browser menu): where a conversation's links open, cookies kept
 * only until Synchord quits, and the sites the Agent is always allowed on,
 * each removable. A page's ⋯ menu has the same switches and opens this card.
 * Nothing where there is no host to keep them.
 */
export function WebBrowserSettingsCard({ focused = false }: { focused?: boolean }) {
  const copy = useUiText().webBrowser;
  const settings = useWebBrowserSettings();
  const [failure, setFailure] = useState<string>();
  const card = useRef<HTMLElement>(null);
  useEffect(() => { if (focused && settings) card.current?.scrollIntoView?.({ block: "start" }); }, [focused, settings]);
  if (!settings) return null;
  const change = (next: Parameters<typeof changeWebBrowserSettings>[0]) => {
    setFailure(undefined);
    void changeWebBrowserSettings(next).catch((cause: unknown) => setFailure(cause instanceof Error ? cause.message : String(cause)));
  };
  return <section aria-labelledby="settings-web-browser" className="settings-card" ref={card}><h3 id="settings-web-browser">{copy.title}</h3>
    <label className="check-setting"><input checked={settings.linksInPanel} onChange={(event) => change({ linksInPanel: event.target.checked })} type="checkbox" />{copy.linksInPanel}</label>
    <p className="settings-explainer">{copy.linksInPanelHelp}</p>
    <label className="check-setting"><input checked={settings.cookiesUntilQuit} onChange={(event) => change({ cookiesUntilQuit: event.target.checked })} type="checkbox" />{copy.cookiesUntilQuit}</label>
    <p className="settings-explainer">{copy.cookiesUntilQuitHelp}</p>
    <h4>{copy.agentSites}</h4>
    <p className="settings-explainer">{copy.agentSitesHelp}</p>
    {settings.agentSites.length === 0
      ? <p className="settings-explainer">{copy.agentSitesNone}</p>
      : <ul aria-label={copy.agentSites} className="agent-site-list">{settings.agentSites.map((site) => <li key={site}>
        <span>{site}</span>
        <button aria-label={copy.removeSite(site)} className="button ghost compact" onClick={() => change({ agentSites: settings.agentSites.filter((kept) => kept !== site) })} type="button">{copy.remove}</button>
      </li>)}</ul>}
    {failure && <div className="connection-notice error" role="alert">{failure}</div>}
  </section>;
}
