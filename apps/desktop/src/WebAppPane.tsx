import type { WebAppId } from "./desktopHostContract";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { usePageCovered } from "./useBrowserPane";
import { useWebApp } from "./useWebApp";
import { webAppName } from "./webAppCatalog";

/**
 * A vendor's web app as a panel tab. The page itself is a native view
 * the host draws over the rectangle this reserves -- which is also why it is
 * hidden while any dialog is open: nothing in the document can appear above it.
 */
export function WebAppPane({ app }: { app: WebAppId }) {
  const text = useUiText().tabs;
  const suspended = usePageCovered();
  const page = useWebApp(app, suspended);
  const state = page.state;
  const error = page.failure ?? state?.error;
  let address = "";
  try { address = state?.url ? new URL(state.url).host : ""; } catch { address = state?.url ?? ""; }
  return (
    <section aria-label={webAppName(app)} className="web-app-pane">
      <div className="web-app-toolbar">
        <button aria-label={text.back} className="icon-button small web-app-back" disabled={!state?.canGoBack} onClick={() => page.navigate("back")} title={text.back} type="button"><Icon name="chevron" size={14} /></button>
        <button aria-label={text.forward} className="icon-button small" disabled={!state?.canGoForward} onClick={() => page.navigate("forward")} title={text.forward} type="button"><Icon name="chevron" size={14} /></button>
        <button aria-label={text.reload} className="icon-button small" onClick={() => page.navigate("reload")} title={text.reload} type="button"><Icon name="reload" size={14} /></button>
        <span className="web-app-address" title={state?.url}>{state?.loading && <span aria-hidden="true" className="web-app-loading" />}{address || webAppName(app)}</span>
        <button aria-label={text.openExternal} className="icon-button small" disabled={!state?.url?.startsWith("https://")} onClick={page.openExternal} title={text.openExternal} type="button"><Icon name="external" size={14} /></button>
      </div>
      {error && <p className="web-app-error" role="alert">{text.loadFailed(error)}</p>}
      {/* The host draws the page over exactly this rectangle; anything rendered
          here would be hidden behind it. */}
      <div className="web-app-viewport" ref={page.frame} />
    </section>
  );
}
