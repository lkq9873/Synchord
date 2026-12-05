import { useEffect, useRef, useState, type FormEvent } from "react";

import type { WebPagePicked } from "./desktopHostContract";
import { invokeHost } from "./desktopHost";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { useDismissablePopover } from "./useDismissablePopover";
import { usePageCovered } from "./useBrowserPane";
import { changeWebBrowserSettings, useWebBrowserSettings } from "./webBrowserSettings";
import { useWebPage } from "./useWebPage";
import { addressToUrl, pageName } from "./webAddress";

/**
 * A web page the user opened in a panel tab: the page's own toolbar,
 * with an address bar that goes wherever is typed into it, a ⋯ menu as a
 * browser's (find, zoom, copy the link, the history, clearing what the pages
 * keep, and the browser's own settings, as Claude desktop's has them), and
 * the rectangle the host draws the page over -- nothing rendered there can be
 * seen.
 */
export function WebPagePane({ page, onOpenHistory, onOpenDownloads, onClearData, onManageSites, lendTo, lent, onLend, onTakeBack, onPointOut }: {
  page: string;
  onOpenHistory: () => void;
  onOpenDownloads: () => void;
  onClearData: () => void;
  /** The sites the Agent is always allowed on, in Settings. */
  onManageSites: () => void;
  /** The Agent of the conversation in view, which the page can be lent to. */
  lendTo?: string;
  /** Who has the page, on which site, and whether it has left it. */
  lent?: { agentName: string; origin: string; suspended: boolean };
  onLend: () => void;
  onTakeBack: () => void;
  /** A pointed-out element with the user's note, as text for the composer. */
  onPointOut?: (reference: string) => void;
}) {
  const uiText = useUiText();
  const text = uiText.tabs;
  const uiCancel = uiText.common.cancel;
  const suspended = usePageCovered();
  const view = useWebPage(page, suspended);
  const browser = useWebBrowserSettings();
  const state = view.state;
  const [address, setAddress] = useState("");
  const [editing, setEditing] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [finding, setFinding] = useState(false);
  /** Bumped to put the caret in the find field once it is drawn. */
  const [findFocus, setFindFocus] = useState(0);
  const [search, setSearch] = useState("");
  const [copied, setCopied] = useState(false);
  /** Pointing out an element: waiting for the click, then the note to add. */
  const [pointing, setPointing] = useState<"picking" | WebPagePicked>();
  const [note, setNote] = useState("");
  const addressField = useRef<HTMLInputElement>(null);
  const findField = useRef<HTMLInputElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  useDismissablePopover(menu, menuOpen, () => setMenuOpen(false));
  // The page's address, unless the user is typing another.
  useEffect(() => { if (!editing) setAddress(state?.url ?? ""); }, [editing, state?.url]);
  // Ctrl+F and Ctrl+L, pressed in the page, are this toolbar's: each press
  // arrives once, as a new `keyPressed`.
  useEffect(() => {
    if (view.keyPressed?.key === "find") openFind();
    else if (view.keyPressed?.key === "address") { addressField.current?.focus(); addressField.current?.select(); }
  }, [view.keyPressed]);
  // Right after the field is drawn, not a frame later: a late focus would
  // take the caret from wherever the user went meanwhile, and close a menu.
  useEffect(() => {
    if (!findFocus) return;
    findField.current?.focus();
    findField.current?.select();
  }, [findFocus]);
  const error = view.failure ?? state?.error;

  function go(event: FormEvent) {
    event.preventDefault();
    const url = addressToUrl(address);
    if (!url) return;
    view.load(url);
    setEditing(false);
    addressField.current?.blur();
  }

  function openFind() {
    setMenuOpen(false);
    setFinding(true);
    setFindFocus((count) => count + 1);
  }

  function closeFind() {
    setFinding(false);
    setSearch("");
    view.stopFind();
  }

  async function pointOut() {
    setMenuOpen(false);
    setPointing("picking");
    setNote("");
    try {
      const picked = await invokeHost("webPagePick", { page });
      setPointing(picked ?? undefined);
    } catch {
      setPointing(undefined);
    }
  }

  function cancelPointing() {
    if (pointing === "picking") void invokeHost("webPageStopPick", { page }).catch(() => undefined);
    setPointing(undefined);
  }

  function addPointed(element: WebPagePicked) {
    const reference = text.elementReference(element.tag, element.name, element.selector, element.url);
    onPointOut?.(note.trim() ? `${reference}: ${note.trim()}` : reference);
    setPointing(undefined);
  }

  function copyLink() {
    setMenuOpen(false);
    const written = state?.url ? navigator.clipboard?.writeText(state.url) : undefined;
    void written?.then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    }).catch(() => undefined);
  }

  return (
    <section aria-label={pageName(state?.url ?? "", state?.title) || text.newPage} className="web-app-pane web-page-pane">
      <form className="web-app-toolbar" onSubmit={go}>
        <button aria-label={text.back} className="icon-button small web-app-back" disabled={!state?.canGoBack} onClick={() => view.navigate("back")} title={text.back} type="button"><Icon name="chevron" size={14} /></button>
        <button aria-label={text.forward} className="icon-button small" disabled={!state?.canGoForward} onClick={() => view.navigate("forward")} title={text.forward} type="button"><Icon name="chevron" size={14} /></button>
        {state?.loading
          ? <button aria-label={text.stop} className="icon-button small" onClick={() => view.navigate("stop")} title={text.stop} type="button"><Icon name="close" size={14} /></button>
          : <button aria-label={text.reload} className="icon-button small" onClick={() => view.navigate("reload")} title={text.reload} type="button"><Icon name="reload" size={14} /></button>}
        <input aria-label={text.address} className="web-page-address" onBlur={() => setEditing(false)} onChange={(event) => { setEditing(true); setAddress(event.target.value); }}
          onFocus={(event) => event.target.select()} onKeyDown={(event) => { if (event.key === "Escape") { setEditing(false); event.currentTarget.blur(); } }}
          placeholder={text.addressPlaceholder} ref={addressField} spellCheck={false} value={address} />
        {state?.zoom && <button className="web-page-zoom" onClick={() => view.zoom("reset")} title={text.zoomReset} type="button">{state.zoom}%</button>}
        {lent ? <span className={`web-page-lent${lent.suspended ? " is-suspended" : ""}`} role="status"
          title={lent.suspended ? text.shareSuspended(siteOf(lent.origin)) : text.sharedWith(lent.agentName, siteOf(lent.origin))}>
          <Icon name="agent" size={13} />
          <span>{lent.suspended ? text.suspendedShort(siteOf(lent.origin)) : text.sharedShort(lent.agentName, siteOf(lent.origin))}</span>
          {lent.suspended && lendTo && <button className="text-button" onClick={onLend} type="button">{text.shareAgain}</button>}
          <button aria-label={text.stopSharing} className="icon-button small" onClick={onTakeBack} title={text.stopSharing} type="button"><Icon name="close" size={12} /></button>
        </span> : lendTo && state?.url?.match(/^https?:/) && <button aria-label={text.share(lendTo)} className="icon-button small web-page-lend" onClick={onLend} title={text.shareHint(lendTo, siteOf(state.url))} type="button"><Icon name="agent" size={14} /></button>}
        {copied && <span className="web-page-copied" role="status">{text.linkCopied}</span>}
        <button aria-label={text.openExternal} className="icon-button small" disabled={!state?.url?.startsWith("https://")} onClick={view.openExternal} title={text.openExternal} type="button"><Icon name="external" size={14} /></button>
        <div className="web-page-menu" ref={menu}>
          <button aria-expanded={menuOpen} aria-haspopup="menu" aria-label={text.more} className="icon-button small" onClick={() => setMenuOpen((open) => !open)} title={text.more} type="button"><Icon name="more" size={14} /></button>
          {menuOpen && <div aria-label={text.more} className="web-page-menu-popover" role="menu">
            <button onClick={openFind} role="menuitem" type="button"><Icon name="search" size={14} /><span>{text.find}</span><kbd>Ctrl+F</kbd></button>
            <div className="web-page-menu-zoom" role="group" aria-label={text.zoom}>
              <span aria-hidden="true" className="web-page-menu-icon" /><span>{text.zoom}</span>
              <button aria-label={text.zoomOut} onClick={() => view.zoom("out")} role="menuitem" title={text.zoomOut} type="button">−</button>
              <button aria-label={text.zoomReset} className="web-page-menu-zoom-level" onClick={() => view.zoom("reset")} role="menuitem" title={text.zoomReset} type="button">{state?.zoom ?? 100}%</button>
              <button aria-label={text.zoomIn} onClick={() => view.zoom("in")} role="menuitem" title={text.zoomIn} type="button">+</button>
            </div>
            <button disabled={!state?.url} onClick={copyLink} role="menuitem" type="button"><Icon name="link" size={14} /><span>{text.copyLink}</span></button>
            {onPointOut && <button disabled={!state?.url} onClick={() => void pointOut()} role="menuitem" type="button"><Icon name="agent" size={14} /><span>{text.pointOut}</span></button>}
            <button onClick={() => { setMenuOpen(false); onOpenHistory(); }} role="menuitem" type="button"><Icon name="history" size={14} /><span>{text.history}</span></button>
            <button onClick={() => { setMenuOpen(false); onOpenDownloads(); }} role="menuitem" type="button"><Icon name="file" size={14} /><span>{text.downloads}</span></button>
            <button className="danger" onClick={() => { setMenuOpen(false); onClearData(); }} role="menuitem" type="button"><Icon name="close" size={14} /><span>{text.clearData}</span></button>
            {browser && <>
              <div className="web-page-menu-divider" role="separator" />
              {([["linksInPanel", text.linksInPanel], ["cookiesUntilQuit", text.cookiesUntilQuit]] as const).map(([key, label]) => (
                <button aria-checked={browser[key]} key={key} onClick={() => void changeWebBrowserSettings({ [key]: !browser[key] })} role="menuitemcheckbox" type="button">
                  <span className="web-page-menu-icon">{browser[key] && <Icon name="check" size={14} />}</span><span>{label}</span>
                </button>
              ))}
              <button onClick={() => { setMenuOpen(false); onManageSites(); }} role="menuitem" type="button"><Icon name="agent" size={14} /><span>{text.agentSites}</span></button>
            </>}
          </div>}
        </div>
      </form>
      {finding && <form className="web-page-find" onSubmit={(event) => { event.preventDefault(); view.find(search, true, true); }}>
        <input aria-label={text.find} onChange={(event) => { setSearch(event.target.value); view.find(event.target.value); }}
          onKeyDown={(event) => {
            if (event.key === "Escape") { event.preventDefault(); closeFind(); }
            else if (event.key === "Enter" && event.shiftKey) { event.preventDefault(); view.find(search, false, true); }
          }}
          placeholder={text.find} ref={findField} spellCheck={false} value={search} />
        <span className="web-page-find-count" role="status">{search && view.found ? (view.found.matches ? text.matchCount(view.found.active, view.found.matches) : text.noMatches) : ""}</span>
        <button aria-label={text.findPrevious} className="icon-button small web-page-find-previous" disabled={!search} onClick={() => view.find(search, false, true)} title={text.findPrevious} type="button"><Icon name="chevron" size={13} /></button>
        <button aria-label={text.findNext} className="icon-button small web-page-find-next" disabled={!search} onClick={() => view.find(search, true, true)} title={text.findNext} type="button"><Icon name="chevron" size={13} /></button>
        <button aria-label={text.closeFind} className="icon-button small" onClick={closeFind} title={text.closeFind} type="button"><Icon name="close" size={13} /></button>
      </form>}
      {pointing === "picking" && <div className="web-page-point" role="status">
        <span>{text.pointOutHint}</span>
        <button className="button ghost compact" onClick={cancelPointing} type="button">{uiCancel}</button>
      </div>}
      {pointing && pointing !== "picking" && <form className="web-page-point" onSubmit={(event) => { event.preventDefault(); addPointed(pointing); }}>
        <code title={pointing.selector}>{pointing.tag}{pointing.name ? ` · ${pointing.name}` : ""}</code>
        <input aria-label={text.pointOutNote} autoFocus onChange={(event) => setNote(event.target.value)} onKeyDown={(event) => { if (event.key === "Escape") cancelPointing(); }} placeholder={text.pointOutNote} value={note} />
        <button className="button primary compact" type="submit">{text.pointOutAdd}</button>
        <button className="button ghost compact" onClick={cancelPointing} type="button">{uiCancel}</button>
      </form>}
      {error && <p className="web-app-error" role="alert">{text.loadFailed(error)}</p>}
      {/* The host draws the page over exactly this rectangle; anything rendered
          here would be hidden behind it. */}
      <div className="web-app-viewport" ref={view.frame} />
    </section>
  );
}

/** A site as the user reads it: its host. */
function siteOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}
