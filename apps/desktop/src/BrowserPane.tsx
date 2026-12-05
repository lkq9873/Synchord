import { useState } from "react";

import { uiTextFor, type Locale } from "./i18n";
import { useBrowserPane, usePageCovered } from "./useBrowserPane";

/**
 * The page the user and the Agent share.
 *
 * The document itself is not rendered here: it is a native view the host draws
 * over the rectangle this component reserves, which is what lets one page be
 * genuinely the same page for both sides rather than a screenshot of one. What
 * this component owns is the page's name, the controls, and the list of elements an
 * inspection found -- the same list an Agent would act through, shown to the
 * user so an action they approve is one they can see described.
 */
export function BrowserPane({ locale, sessionId, agentName = "Agent", onShowPage, onTakeBack }: {
  locale: Locale;
  sessionId?: string;
  /** Whose page this is, as the tab names it. */
  agentName?: string;
  /** A page the user lent from its tab is shown there, not here. */
  onShowPage?: (page: string) => void;
  onTakeBack?: (page: string) => void;
}) {
  const uiText = uiTextFor(locale);
  const suspended = usePageCovered();
  const pane = useBrowserPane(sessionId, suspended);
  const { state } = pane;
  const [typing, setTyping] = useState<{ ref: string; value: string }>();
  const page = state.page;
  const userDriving = page?.owner === "user";

  return <section className="browser-pane">
    {/* The Agent opens its own pages with its browser tools; the user's
        pages are tabs of their own, lent from there. The address box
        this pane once had made it a second browser beside those tabs. */}
    {state.error && <p role="alert">{state.error}</p>}
    {!sessionId && <p className="settings-explainer">{uiText.workbench.browserNoSession}</p>}
    {sessionId && !page && <p className="settings-explainer">{uiText.workbench.browserEmpty(agentName)}</p>}

    {page && <>
      <div className="browser-status">
        <strong title={page.url}>{page.title || page.url || "…"}</strong>
        {page.loading && <span className="browser-loading">•</span>}
        {page.error && <span role="alert">{page.error}</span>}
      </div>

      {/* The host draws the page over exactly this rectangle. It is empty on
          purpose: anything rendered here would be hidden behind the page. A
          page the user lent is drawn in its own tab instead. */}
      {page.shared
        ? <div className="browser-lent">
          <p>{page.shared.suspended ? uiText.tabs.shareSuspended(page.shared.origin) : uiText.tabs.browserShared(page.title || page.url)}</p>
          <div className="browser-actions">
            {onShowPage && <button className="button secondary" onClick={() => onShowPage(page.shared!.page)} type="button">{uiText.tabs.showSharedPage}</button>}
            {onTakeBack && <button className="button ghost" onClick={() => onTakeBack(page.shared!.page)} type="button">{uiText.tabs.stopSharing}</button>}
          </div>
        </div>
        : <div className="browser-viewport" ref={pane.frame} />}

      <p className={userDriving ? "browser-control user" : "browser-control"}>
        {userDriving ? uiText.workbench.browserUserControl : uiText.workbench.browserAgentControl}
      </p>

      <div className="browser-actions">
        <button className="button secondary" disabled={state.busy} onClick={() => void pane.inspect()} type="button">{uiText.workbench.browserInspect}</button>
        <button className="button secondary" disabled={state.busy} onClick={() => void pane.screenshot()} type="button">{uiText.workbench.browserScreenshot}</button>
        <button className="button ghost" onClick={() => void pane.stop()} type="button">{uiText.workbench.browserStop}</button>
        <button className="button ghost" onClick={() => void pane.setOwner(userDriving ? "agent" : "user")} type="button">
          {userDriving ? uiText.workbench.browserReturnControl : uiText.workbench.browserTakeControl}
        </button>
        <button className="button ghost" onClick={() => void pane.close()} type="button">{uiText.common.close}</button>
      </div>

      {state.elements.length > 0 && <details className="browser-elements">
        <summary>{uiText.workbench.browserElements}: {state.elements.length}{state.omitted > 0 ? ` · ${uiText.workbench.browserOmitted(state.omitted)}` : ""}</summary>
        <ul>
          {state.elements.map((element) => <li key={element.ref}>
            <code>{element.role}</code>
            <span>{element.name ?? element.tag}</span>
            <button className="button ghost" disabled={state.busy || userDriving} onClick={() => void pane.click(element.ref)} type="button">{uiText.workbench.browserClick}</button>
            {element.editable && <button className="button ghost" disabled={state.busy || userDriving} onClick={() => setTyping({ ref: element.ref, value: element.value ?? "" })} type="button">{uiText.workbench.browserType}</button>}
          </li>)}
        </ul>
      </details>}

      {typing && <form className="browser-typing" onSubmit={(event) => {
        event.preventDefault();
        const pending = typing;
        setTyping(undefined);
        void pane.type(pending.ref, pending.value);
      }}>
        <input aria-label={uiText.workbench.browserType} onChange={(event) => setTyping({ ref: typing.ref, value: event.currentTarget.value })} type="text" value={typing.value} />
        <button className="button primary" type="submit">{uiText.workbench.browserType}</button>
        <button className="button ghost" onClick={() => setTyping(undefined)} type="button">{uiText.common.cancel}</button>
      </form>}

      {state.shot && <figure className="browser-shot">
        <img alt={uiText.workbench.browserScreenshot} src={state.shot.dataUrl} />
        <figcaption>{state.shot.width}×{state.shot.height} · {Math.round(state.shot.bytes / 1024)} KiB</figcaption>
      </figure>}
    </>}
  </section>;
}
