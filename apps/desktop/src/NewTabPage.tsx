import { useEffect, useState } from "react";

import { bookmarkPicture } from "./bookmarkPicture";
import { invokeHost } from "./desktopHost";
import type { WebAppId, WebHistoryEntry } from "./desktopHostContract";
import { Icon, type IconName } from "./Icon";
import { useUiText } from "./locale";
import { addressToUrl, pageName } from "./webAddress";
import {
  BOOKMARK_TITLE_MAX,
  MAX_BOOKMARKS,
  bookmarkApp,
  bookmarkId,
  bookmarkInitial,
  bookmarkMark,
  bookmarkUrl,
  readBookmarks,
  writeBookmarks,
  type WebBookmark,
} from "./webBookmarks";
import type { DockView } from "./WorkbenchTools";

export interface NewTabTool {
  view: DockView;
  label: string;
  icon: IconName;
  /** The chord that opens it, as the user reads it. */
  shortcut?: string;
}

/** The terminal, the first of the tiles: it opens under the conversation, not as a tab. */
export interface NewTabTerminal {
  label: string;
  shortcut?: string;
  /** Terminals open, said beside its name. */
  count: number;
  disabled?: boolean;
  onPress: () => void;
}

/** What the editor holds: a bookmark being added has no id yet. */
type Draft = Omit<WebBookmark, "id"> & { id?: string };

/**
 * What a new panel tab offers, as Codex's does: an address to open or
 * search for, the browser's history, downloads and clearing what the
 * pages keep (they were only in an open page's menu),
 * the pages gone to lately, each removable, the workbench's tools, and
 * bookmarks, each drawn with its site's own icon where the person
 * gave it none. Choosing one turns this tab into it.
 */
export function NewTabPage({ tools, terminal, onOpen, onAddress, onClearData }: { tools: readonly NewTabTool[]; terminal?: NewTabTerminal; onOpen: (view: DockView) => void; onAddress?: (url: string) => void; onClearData?: () => void }) {
  const text = useUiText().tabs;
  const [address, setAddress] = useState("");
  const [recent, forget] = useRecentPages(Boolean(onAddress));
  const [bookmarks, setBookmarks] = useState(() => readBookmarks());
  const [draft, setDraft] = useState<Draft>();
  const [refused, setRefused] = useState<string>();

  /** A vendor's own address opens its app, signed in; any other, as a page. */
  function open(bookmark: WebBookmark) {
    const app = bookmarkApp(bookmark.url);
    if (app) onOpen(`web:${app}`);
    else onAddress?.(bookmark.url);
  }
  function keep(next: WebBookmark[]): boolean {
    if (!writeBookmarks(next)) { setRefused(text.bookmarkNotKept); return false; }
    setBookmarks(readBookmarks());
    setRefused(undefined);
    return true;
  }
  function save(bookmark: Draft) {
    const kept: WebBookmark = { ...bookmark, id: bookmark.id ?? bookmarkId() };
    const at = bookmarks.findIndex((entry) => entry.id === kept.id);
    if (keep(at < 0 ? [...bookmarks, kept] : bookmarks.map((entry) => entry.id === kept.id ? kept : entry))) setDraft(undefined);
  }
  function remove(id: string) {
    if (keep(bookmarks.filter((entry) => entry.id !== id))) setDraft(undefined);
  }
  const full = bookmarks.length >= MAX_BOOKMARKS;

  return (
    <section aria-label={text.newTab} className="new-tab-page">
      {onAddress && <form className="new-tab-address" onSubmit={(event) => {
        event.preventDefault();
        const url = addressToUrl(address);
        if (url) onAddress(url);
      }}>
        <Icon name="globe" size={15} />
        {/* A new tab is for going somewhere, as a browser's is. */}
        <input aria-label={text.address} autoFocus onChange={(event) => setAddress(event.target.value)} placeholder={text.addressPlaceholder} spellCheck={false} value={address} />
      </form>}
      {/* Every tool the same size, four to a row (Codex's three large tiles were copied with no use behind them). */}
      <div aria-label={text.tools} className="new-tab-tools" role="group">
        {terminal && <button className="new-tab-tool" disabled={terminal.disabled} onClick={terminal.onPress} title={terminal.shortcut ? `${terminal.label} (${terminal.shortcut})` : terminal.label} type="button">
          <Icon name="command" size={17} />
          <span>{terminal.label}{terminal.count > 0 ? ` (${terminal.count})` : ""}</span>
        </button>}
        {tools.map((tool) => (
          <button className="new-tab-tool" key={tool.view} onClick={() => onOpen(tool.view)} title={tool.shortcut ? `${tool.label} (${tool.shortcut})` : tool.label} type="button">
            <Icon name={tool.icon} size={17} />
            <span>{tool.label}</span>
          </button>
        ))}
      </div>
      <section className="new-tab-section">
        <h3>{text.bookmarks}</h3>
        {draft && <BookmarkEditor draft={draft} key={draft.id ?? "new"} onCancel={() => setDraft(undefined)} onDelete={draft.id ? () => remove(draft.id!) : undefined} onSave={save} />}
        <div className="new-tab-apps new-tab-bookmarks">
          {bookmarks.map((bookmark) => {
            const app = bookmarkApp(bookmark.url);
            const name = bookmark.title || hostOf(bookmark.url);
            return <div className="new-tab-bookmark" key={bookmark.id}>
              <button className="new-tab-app" disabled={!app && !onAddress} onClick={() => open(bookmark)} title={bookmark.url} type="button">
                <BookmarkMark app={app} bookmark={bookmark} />
                <strong>{name}</strong>
                <small>{hostOf(bookmark.url)}</small>
              </button>
              <button aria-label={text.editBookmark(name)} className="new-tab-bookmark-edit" onClick={() => setDraft(bookmark)} title={text.editBookmark(name)} type="button"><Icon name="pencil" size={13} /></button>
            </div>;
          })}
          <button className="new-tab-app new-tab-bookmark-add" disabled={full} onClick={() => setDraft({ title: "", url: "" })} title={full ? text.bookmarksFull(MAX_BOOKMARKS) : undefined} type="button">
            <span aria-hidden="true" className="new-tab-app-mark add"><Icon name="plus" size={14} /></span>
            <strong>{text.addBookmark}</strong>
          </button>
        </div>
        {refused && <p className="new-tab-error" role="alert">{refused}</p>}
      </section>
      {onAddress && recent.length > 0 && <section className="new-tab-section">
        <h3>{text.recent}</h3>
        <div className="new-tab-recent">
          {recent.map((entry) => {
            const host = hostOf(entry.url);
            const kept = bookmarks.some((bookmark) => bookmark.url === entry.url);
            return <div className="new-tab-bookmark" key={entry.url}>
              <button className="new-tab-recent-page" onClick={() => onAddress(entry.url)} title={entry.url} type="button">
                <SiteIcon url={entry.url} /><span><strong>{pageName(entry.url, entry.title)}</strong><small>{host}</small></span>
              </button>
              <span className="new-tab-recent-actions">
                {/* One press from a page just visited to a bookmark of it. */}
                {!kept && !full && bookmarkUrl(entry.url) === entry.url && <button aria-label={text.bookmarkPage(pageName(entry.url, entry.title))} className="new-tab-bookmark-edit" onClick={() => setDraft({ title: entry.title.trim().slice(0, BOOKMARK_TITLE_MAX), url: entry.url })} title={text.bookmarkPage(pageName(entry.url, entry.title))} type="button"><Icon name="plus" size={13} /></button>}
                <button aria-label={text.removeFromHistory(pageName(entry.url, entry.title))} className="new-tab-bookmark-edit" onClick={() => forget(entry.url)} title={text.removeFromHistory(pageName(entry.url, entry.title))} type="button"><Icon name="close" size={12} /></button>
              </span>
            </div>;
          })}
        </div>
      </section>}
      {/* The browser's own pages last, as small links. */}
      {onAddress && <div className="new-tab-browser">
        <button className="text-button" onClick={() => onOpen("history")} type="button"><Icon name="history" size={13} />{text.history}</button>
        <button className="text-button" onClick={() => onOpen("downloads")} type="button"><Icon name="file" size={13} />{text.downloads}</button>
        {onClearData && <button className="text-button" onClick={onClearData} type="button"><Icon name="close" size={13} />{text.clearData}</button>}
      </div>}
    </section>
  );
}

function hostOf(url: string): string {
  try { return new URL(url).host.replace(/^www\./, ""); } catch { return url; }
}

/**
 * A bookmark's icon: its picture, else its own mark, else its site's own icon
 * as a browser shows one, else -- for a vendor's
 * app -- that vendor's coloured initial, else the title's initial on a plain
 * disc.
 */
function BookmarkMark({ bookmark, app }: { bookmark: Pick<WebBookmark, "title" | "url" | "mark" | "picture">; app?: WebAppId }) {
  const site = useSiteIcon(bookmark.picture || bookmark.mark ? undefined : bookmark.url);
  if (bookmark.picture) return <span aria-hidden="true" className="new-tab-app-mark picture"><img alt="" src={bookmark.picture} /></span>;
  if (bookmark.mark) return <span aria-hidden="true" className="new-tab-app-mark own">{bookmark.mark}</span>;
  if (site) return <span aria-hidden="true" className="new-tab-app-mark site"><img alt="" src={site} /></span>;
  return <span aria-hidden="true" className={`new-tab-app-mark ${app ?? "own"}`}>{bookmarkInitial(bookmark)}</span>;
}

/** A recent page's site icon, else the globe. */
function SiteIcon({ url }: { url: string }) {
  const site = useSiteIcon(url);
  return site ? <img alt="" aria-hidden="true" className="new-tab-site-icon" src={site} /> : <Icon name="globe" size={14} />;
}

/** Each site's icon asked of the host once while the workbench runs (`webFavicons.ts` keeps them). */
const siteIcons = new Map<string, Promise<string | null>>();

function useSiteIcon(url: string | undefined): string | null {
  const [icon, setIcon] = useState<string | null>(null);
  useEffect(() => {
    setIcon(null);
    if (!url) return;
    let origin: string;
    try { origin = new URL(url).origin; } catch { return; }
    let asked = siteIcons.get(origin);
    if (!asked) {
      asked = invokeHost("webFavicon", { url }).then((found) => typeof found === "string" && found.startsWith("data:image/") ? found : null, () => null);
      siteIcons.set(origin, asked);
    }
    let live = true;
    void asked.then((found) => { if (live) setIcon(found); });
    return () => { live = false; };
  }, [url]);
  return icon;
}

/** Adds or edits one bookmark in place, above the tiles. */
function BookmarkEditor({ draft, onSave, onCancel, onDelete }: { draft: Draft; onSave: (bookmark: Draft) => void; onCancel: () => void; onDelete?: () => void }) {
  const uiText = useUiText();
  const text = uiText.tabs;
  const [url, setUrl] = useState(draft.url);
  const [title, setTitle] = useState(draft.title);
  const [mark, setMark] = useState(draft.mark ?? "");
  const [picture, setPicture] = useState(draft.picture);
  const [error, setError] = useState<string>();
  const address = bookmarkUrl(url);
  const preview = { title: title.trim(), url: address ?? "", mark: bookmarkMark(mark), picture };
  async function choosePicture(file: File | undefined) {
    if (!file) return;
    const made = await bookmarkPicture(file);
    setError(made ? undefined : text.bookmarkPictureRejected);
    if (made) setPicture(made);
  }
  return <form aria-label={draft.id ? text.editBookmark(draft.title || hostOf(draft.url)) : text.addBookmark} className="new-tab-bookmark-editor" onKeyDown={(event) => { if (event.key === "Escape") { event.stopPropagation(); onCancel(); } }} onSubmit={(event) => {
    event.preventDefault();
    if (!address) { setError(text.bookmarkBadUrl); return; }
    const own = bookmarkMark(mark);
    onSave({ ...(draft.id ? { id: draft.id } : {}), title: title.trim().slice(0, BOOKMARK_TITLE_MAX), url: address, ...(picture ? { picture } : own ? { mark: own } : {}) });
  }}>
    <label>{text.bookmarkUrl}<input autoFocus onChange={(event) => { setUrl(event.target.value); setError(undefined); }} placeholder="example.com" spellCheck={false} value={url} /></label>
    <label>{text.bookmarkTitle}<input maxLength={BOOKMARK_TITLE_MAX} onChange={(event) => setTitle(event.target.value)} placeholder={address ? hostOf(address) : text.bookmarkTitlePlaceholder} value={title} /></label>
    <div className="new-tab-bookmark-icon">
      {/* The tile's mark as it will be, beside what makes it. */}
      <label>{text.bookmarkIcon}<span className="new-tab-bookmark-icon-input"><BookmarkMark app={address ? bookmarkApp(address) : undefined} bookmark={preview} /><input aria-label={text.bookmarkIcon} disabled={Boolean(picture)} maxLength={16} onChange={(event) => setMark(event.target.value)} placeholder={text.bookmarkIconPlaceholder} value={mark} /></span></label>
      <label className="button secondary compact">{text.bookmarkPicture}<input accept="image/png,image/jpeg,image/webp" aria-label={text.bookmarkPicture} hidden onChange={(event) => { void choosePicture(event.target.files?.[0]); event.currentTarget.value = ""; }} type="file" /></label>
      {picture && <button className="button ghost compact" onClick={() => setPicture(undefined)} type="button">{text.bookmarkRemovePicture}</button>}
    </div>
    {error && <p className="new-tab-error" role="alert">{error}</p>}
    <p className="new-tab-note">{text.bookmarksNote}</p>
    <div className="new-tab-bookmark-actions">
      {onDelete && <button className="button ghost compact new-tab-bookmark-delete" onClick={onDelete} type="button"><Icon name="trash" size={13} />{text.bookmarkDelete}</button>}
      <button className="button ghost compact" onClick={onCancel} type="button">{uiText.common.cancel}</button>
      <button className="button primary compact" type="submit">{text.bookmarkSave}</button>
    </div>
  </form>;
}

/**
 * The last few pages the user went to, one per address, newest first, and
 * how one is forgotten: every visit of it leaves the history, and the list is
 * read again.
 */
function useRecentPages(enabled: boolean): [WebHistoryEntry[], (url: string) => void] {
  const [recent, setRecent] = useState<WebHistoryEntry[]>([]);
  const [generation, setGeneration] = useState(0);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    invokeHost("webHistoryList", { limit: 60 })
      .then((entries) => {
        if (!live || !Array.isArray(entries)) return;
        const seen = new Set<string>();
        setRecent(entries.filter((entry) => !seen.has(entry.url) && seen.add(entry.url)).slice(0, 6));
      })
      .catch(() => undefined);
    return () => { live = false; };
  }, [enabled, generation]);
  const forget = (url: string) => {
    setRecent((current) => current.filter((entry) => entry.url !== url));
    void invokeHost("webHistoryRemove", { url }).catch(() => undefined).finally(() => setGeneration((value) => value + 1));
  };
  return [recent, forget];
}
