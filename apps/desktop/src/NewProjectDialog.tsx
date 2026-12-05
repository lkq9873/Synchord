import { useEffect, useRef, useState } from "react";

import type { AgentEnvironment } from "./desktopHostContract";
import type { ListFoldersResponse } from "./generated/ListFoldersResponse";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { insideWsl, SideMenu, wslPathOf, type ProjectSide } from "./ProjectSides";
import { serviceMessage } from "./serviceText";
import { useDismissablePopover } from "./useDismissablePopover";
import { broadWorkspaceRoot, workspaceDisplayName } from "./workspacePaths";

/** agentd keeps a project's first folder and at most 32 more (as ProjectDialog). */
const MAX_FOLDERS = 33;

/**
 * The New project card, for the sidebar's button and the start page's project
 * list alike (after Codex desktop's): a name, and the
 * folders, all on one side. This computer opens Windows' own folder dialog;
 * WSL is browsed here, in WSL's own paths, from its home. A WSL folder chosen
 * on This computer stays a Windows project, as the person chose, said with
 * what it costs and a way to add it on WSL instead.
 */
export function NewProjectDialog({ sides, initialSide, wslDistro, listFolders, pickWindowsFolder, onCreate, onClose, onConnectSide }: {
  sides: readonly ProjectSide[];
  initialSide: AgentEnvironment;
  /** WSL's distribution, which a `\\wsl.localhost` folder must be in to move there. */
  wslDistro?: string;
  listFolders: (environment: AgentEnvironment, path?: string) => Promise<ListFoldersResponse>;
  pickWindowsFolder: () => Promise<string | null>;
  onCreate: (project: { environment: AgentEnvironment; name?: string; folders: string[] }) => Promise<void>;
  onClose: () => void;
  /** Connects a side whose service is not connected, greyed in the menu of sides. */
  onConnectSide?: (side: AgentEnvironment) => void;
}) {
  const uiText = useUiText();
  const text = uiText.workspaceHome.newProject;
  const locale = useLocale();
  // On a side that is connected: one that is not cannot list or keep a project.
  const [side, setSide] = useState<AgentEnvironment>(() => sides.some((each) => each.environment === initialSide && !each.state) ? initialSide
    : (sides.find((each) => !each.state) ?? sides[0])?.environment ?? initialSide);
  const [name, setName] = useState("");
  const [folders, setFolders] = useState<string[]>([]);
  const [menuOpen, setMenuOpen] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [picking, setPicking] = useState(false);
  const [creating, setCreating] = useState(false);
  const [failure, setFailure] = useState<string>();
  const menuRef = useRef<HTMLDivElement>(null);
  useDismissablePopover(menuRef, menuOpen, () => setMenuOpen(false));
  // Escape leaves the folder browser first, then the card.
  const dismiss = () => {
    if (browsing) setBrowsing(false);
    else if (!creating) onClose();
  };
  const dialogRef = useModalBehavior(true, dismiss);
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));
  const current = sides.find((each) => each.environment === side);
  const wsl = sides.find((each) => each.environment === "wsl" && !each.state);

  function add(path: string) {
    setFailure(undefined);
    if (folders.includes(path)) {
      setFailure(uiText.workspaceHome.folderAlreadyThere);
      return;
    }
    if (broadWorkspaceRoot(path) && !globalThis.confirm(uiText.workspacePicker.broadRootWarning)) return;
    setFolders((list) => [...list, path]);
  }

  async function addOn(chosen: AgentEnvironment) {
    setMenuOpen(false);
    setSide(chosen);
    setFailure(undefined);
    if (chosen !== "windows") {
      setBrowsing(true);
      return;
    }
    setPicking(true);
    try {
      const picked = await pickWindowsFolder();
      if (picked) add(picked);
    } catch (cause) {
      setFailure(said(cause));
    } finally {
      setPicking(false);
    }
  }

  async function create() {
    setFailure(undefined);
    setCreating(true);
    try {
      await onCreate({ environment: side, ...(name.trim() ? { name: name.trim() } : {}), folders });
    } catch (cause) {
      setFailure(said(cause));
      setCreating(false);
    }
  }

  // Every folder is WSL's, written as Windows reaches it, in the distribution
  // WSL runs: the whole project can be added there instead.
  const onWsl = side === "windows" && wsl && folders.length > 0 && folders.every((path) => wslPathOf(path, wslDistro) !== undefined)
    ? folders.map((path) => wslPathOf(path, wslDistro)!) : undefined;

  return (
    <div className="dialog-backdrop" role="presentation" onClick={dismiss}>
      <div aria-labelledby="new-project-title" aria-modal="true" className="rewind-dialog new-project-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        {browsing && current ? (
          <FolderBrowser environment={side} listFolders={listFolders} onCancel={() => setBrowsing(false)}
            onChoose={(path) => { setBrowsing(false); add(path); }} title={text.browseTitle(current.name)} />
        ) : <>
          <div className="new-project-head">
            <h2 id="new-project-title">{text.title}</h2>
            <button aria-label={uiText.common.close} className="dialog-close" disabled={creating} onClick={onClose} title={uiText.common.close} type="button"><Icon name="close" size={14} /></button>
          </div>
          <label className="new-project-name">
            <Icon name="folder" size={16} />
            <input aria-label={text.namePlaceholder} autoFocus disabled={creating} maxLength={80} onChange={(event) => setName(event.target.value)}
              placeholder={folders[0] ? workspaceDisplayName(folders[0]) : text.namePlaceholder} value={name} />
          </label>
          <div className="new-project-folders-head">
            <span>{text.folders}</span>
            {folders.length > 0 && current && <span className="new-project-side"><Icon name={current.environment === "windows" ? "laptop" : "terminal"} size={13} />{current.name}</span>}
          </div>
          <div className="new-project-folders">
            {folders.length === 0 ? (
              <div className="new-project-first" ref={menuRef}>
                {sides.length > 1 ? (
                  <button aria-expanded={menuOpen} aria-haspopup="menu" aria-label={[text.addOnBefore, current?.name, text.addOnAfter].filter(Boolean).join(" ")} className="new-project-add-on"
                    disabled={picking || creating} onClick={() => setMenuOpen((now) => !now)} type="button">
                    {text.addOnBefore && <span>{text.addOnBefore}</span>}<strong>{current?.name}</strong>{text.addOnAfter && <span>{text.addOnAfter}</span>}
                    <span aria-hidden="true" className="composer-config-chevron"><Icon name="chevron" size={11} /></span>
                  </button>
                ) : (
                  <button className="new-project-add-on" disabled={picking || creating} onClick={() => void addOn(side)} type="button">
                    <Icon name="folderPlus" size={15} /><span>{picking ? uiText.workspacePicker.opening : text.addAnother}</span>
                  </button>
                )}
                {menuOpen && <SideMenu label={text.chooseSide} onChoose={(chosen) => void addOn(chosen)} onConnect={onConnectSide} side={side} sides={sides} />}
              </div>
            ) : (
              <ul aria-label={text.folders}>
                {folders.map((path) => (
                  <li key={path}>
                    <Icon name="folder" size={16} />
                    <span className="project-folder-copy"><strong>{workspaceDisplayName(path)}</strong><small title={path}><bdi>{path}</bdi></small></span>
                    <button aria-label={uiText.workspaceHome.removeFolder(workspaceDisplayName(path))} className="icon-button small" disabled={creating}
                      onClick={() => setFolders((list) => list.filter((item) => item !== path))} title={uiText.workspaceHome.removeFolder(workspaceDisplayName(path))} type="button"><Icon name="close" size={13} /></button>
                  </li>
                ))}
                <li>
                  <button className="new-project-add-another" disabled={picking || creating || folders.length >= MAX_FOLDERS} onClick={() => void addOn(side)} type="button">
                    <Icon name="folderPlus" size={16} /><span>{picking ? uiText.workspacePicker.opening : text.addAnother}</span>
                  </button>
                </li>
              </ul>
            )}
          </div>
          {side === "windows" && folders.some(insideWsl) && (
            <div className="new-project-warning" role="note">
              <Icon name="warning" size={16} />
              <strong>{text.wslOnWindowsTitle}</strong>
              <p>{text.wslOnWindowsBody}</p>
              {onWsl && wsl && <button className="text-button" disabled={creating} onClick={() => { setSide("wsl"); setFolders(onWsl); }} type="button">{text.moveToWsl(wsl.name)}</button>}
            </div>
          )}
          {failure && <p className="project-dialog-failure" role="alert">{failure}</p>}
          <div className="rewind-actions">
            <button className="button primary" disabled={folders.length === 0 || picking || creating} onClick={() => void create()} type="button">{creating ? text.creating : text.create}</button>
            <button className="button ghost" disabled={creating} onClick={onClose} type="button">{uiText.common.cancel}</button>
          </div>
        </>}
      </div>
    </div>
  );
}

/**
 * One side's folders, browsed from `start` (its home when absent); a click
 * goes into one. Also the project dialog's, for a WSL project's folders.
 */
export function FolderBrowser({ environment, title, titleId = "new-project-title", start, listFolders, onCancel, onChoose }: {
  environment: AgentEnvironment;
  title: string;
  /** The id its heading takes: the dialog it is in is named by it. */
  titleId?: string;
  start?: string;
  listFolders: (environment: AgentEnvironment, path?: string) => Promise<ListFoldersResponse>;
  onCancel: () => void;
  onChoose: (path: string) => void;
}) {
  const uiText = useUiText();
  const text = uiText.workspaceHome.newProject;
  const locale = useLocale();
  const [listing, setListing] = useState<ListFoldersResponse>();
  const [typed, setTyped] = useState("");
  const [showHidden, setShowHidden] = useState(false);
  const [reading, setReading] = useState(true);
  const [failure, setFailure] = useState<string>();
  // Only the latest request's answer is shown: a slow folder cannot overwrite a later one.
  const latest = useRef(0);

  async function open(path?: string) {
    const request = ++latest.current;
    setReading(true);
    setFailure(undefined);
    try {
      const listed = await listFolders(environment, path);
      if (request !== latest.current) return;
      setListing(listed);
      setTyped(listed.path);
      setShowHidden(false);
    } catch (cause) {
      if (request === latest.current) setFailure(serviceMessage(locale, cause instanceof Error ? cause.message : String(cause)));
    } finally {
      if (request === latest.current) setReading(false);
    }
  }

  useEffect(() => {
    void open(start);
    // Once, from where it starts: later folders are opened by the person.
  }, []);

  const visible = listing?.folders.filter((folder) => !folder.hidden) ?? [];
  const hidden = listing?.folders.filter((folder) => folder.hidden) ?? [];
  const shown = showHidden ? [...visible, ...hidden] : visible;
  return <>
    <div className="new-project-head">
      <h2 id={titleId}>{title}</h2>
      <button aria-label={uiText.common.close} className="dialog-close" onClick={onCancel} title={uiText.common.close} type="button"><Icon name="close" size={14} /></button>
    </div>
    <form className="folder-browser-path" onSubmit={(event) => { event.preventDefault(); if (typed.trim()) void open(typed.trim()); }}>
      <button aria-label={text.up} className="icon-button small" disabled={!listing?.parent || reading} onClick={() => void open(listing?.parent)} title={text.up} type="button"><Icon name="arrowUp" size={15} /></button>
      <input aria-label={text.path} onChange={(event) => setTyped(event.target.value)} spellCheck={false} value={typed} />
    </form>
    <ul aria-busy={reading} aria-label={title} className="folder-browser-list">
      {shown.map((folder) => (
        <li key={folder.path}>
          <button disabled={reading} onClick={() => void open(folder.path)} type="button"><Icon name="folder" size={16} /><span>{folder.name}</span></button>
        </li>
      ))}
      {!listing && reading && <li className="folder-browser-note">{text.reading}</li>}
      {listing && shown.length === 0 && <li className="folder-browser-note">{text.noFolders}</li>}
    </ul>
    {hidden.length > 0 && <button className="text-button folder-browser-hidden" onClick={() => setShowHidden((now) => !now)} type="button">{showHidden ? text.hideHidden : text.showHidden(hidden.length)}</button>}
    {listing?.truncated && <p className="folder-browser-note">{text.truncated}</p>}
    {failure && <p className="project-dialog-failure" role="alert">{failure}</p>}
    <div className="rewind-actions">
      <button className="button primary" disabled={!listing || reading} onClick={() => { if (listing) onChoose(listing.path); }} type="button">{text.useFolder}</button>
      <button className="button ghost" onClick={onCancel} type="button">{uiText.common.cancel}</button>
    </div>
  </>;
}
