import { Fragment, useId, useMemo, useRef, useState } from "react";

import type { DurableProject } from "./generated/DurableProject";
import { pickWorkspacePath } from "./rpc";
import { useComposerPopoverPosition } from "./useComposerPopoverPosition";
import { useDismissablePopover } from "./useDismissablePopover";
import { useUiText } from "./locale";
import {
  broadWorkspaceRoot,
  hideRecent,
  projectDisplayName,
  projectExtraFolders,
  readHiddenRecents,
  recentWorkspacePaths,
  validAgentWorkspacePath,
  workspaceDisplayName,
} from "./workspacePaths";
import { Icon } from "./Icon";

function storage(): Storage | undefined {
  try { return window.localStorage; } catch { return undefined; }
}

/**
 * The workspace selector, rebuilt around one decision instead of five.
 *
 * The shipped picker stacks a heading, a native-browse block, the whole
 * worktree manager, a recent-project list and a path form inside a dropdown
 * pinned to the left rail's width. Measured, its natural height is roughly
 * 820px against a 620px default window, and `.workspace-picker-menu` sets
 * `overflow: hidden` with no `max-height`, so the overflow is not scrolled —
 * it is cut off. Five of the application's seven `font-size: 7px` rules are in
 * this one component.
 *
 * Two changes carry the rest:
 *
 * 1. **Filtering and typing are the same field.** Choosing a recent workspace
 *    and entering an absolute path were two separate controls at opposite ends
 *    of the dropdown, though both answer one question. One combobox filters the
 *    recent list as you type and offers the typed path itself as the first
 *    option once it is a valid absolute path.
 * 2. **The list scrolls and the popover is bounded.** Nothing is clipped, so
 *    the number of recent projects stops deciding whether the form below them
 *    is reachable.
 *
 * Worktrees left for their own dialog, and this keeps only a link to them.
 *
 * Was redesign-shell only while the two shells could be compared; it is the
 * only workspace selector now.
 */

interface Option {
  path: string;
  typed: boolean;
}

/**
 * The options a query produces, in the order they are offered.
 *
 * Exported for its own test: the ordering rule — a valid typed path always
 * first, and never duplicated by the recent entry it matches — is the piece
 * that decides what Enter does, and that is worth asserting away from the DOM.
 */
export function workspaceOptions(recent: string[], query: string, names: ReadonlyMap<string, string> = new Map()): Option[] {
  const trimmed = query.trim();
  // A project is found by the name the person gave it as well as by its path.
  const matches = trimmed
    ? recent.filter((path) => [path, names.get(path) ?? ""].some((text) => text.toLocaleLowerCase().includes(trimmed.toLocaleLowerCase())))
    : recent;
  // A typed path that is already in the list is one option, not two: offering
  // it twice would make the first Enter and the second do the same thing while
  // looking like a choice.
  const typedIsNew = validAgentWorkspacePath(trimmed) && !recent.includes(trimmed);
  return typedIsNew ? [{ path: trimmed, typed: true }, ...matches.map((path) => ({ path, typed: false }))] : matches.map((path) => ({ path, typed: false }));
}

export function WorkspaceSelector({
  currentSessionPath,
  compact = false,
  look,
  disabled,
  distro,
  onManageWorktrees,
  onSelect,
  projects,
  selectedPath,
  withoutProject,
  triggerName,
  sides,
  onNewProject,
  emptyNote,
}: {
  currentSessionPath?: string;
  compact?: boolean;
  /**
   * The start page's: a chip with its folder above the composer, beside the
   * Agent and the branch (the row under the
   * composer is the conversation's), its menu opening where there is room.
   */
  look?: "chip";
  disabled: boolean;
  distro?: string;
  onManageWorktrees?: () => void;
  onSelect: (path: string) => void;
  projects: DurableProject[];
  selectedPath: string;
  /**
   * Starting with no project at all: offered first, in a folder
   * Synchord makes for the conversation. Absent where it is not offered.
   */
  withoutProject?: { chosen: boolean; onChoose: () => void };
  /** The name the chip shows, where the folder's own is not the project's (a worktree's). */
  triggerName?: string;
  /**
   * Both services running: each project's
   * side, its list grouped by them.
   */
  sides?: { places: ReadonlyMap<string, string> };
  /**
   * The New project card, offered at the list's foot in place of opening a
   * folder (the start page's: the card asks where the folders are).
   */
  onNewProject?: () => void;
  /** Said where the list has no project yet: the start page's side with none. */
  emptyNote?: string;
}) {
  const uiText = useUiText();
  const listId = useId();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const [browsing, setBrowsing] = useState(false);
  const [browseError, setBrowseError] = useState<string>();
  // The broad-root acknowledgement is per candidate path, not a sticky flag:
  // confirming "/" once must not pre-confirm "/mnt/c" later.
  const [confirming, setConfirming] = useState<string>();
  const rootRef = useRef<HTMLDivElement>(null);

  const [hidden, setHidden] = useState(() => readHiddenRecents(storage()));
  const recent = useMemo(() => recentWorkspacePaths(projects, hidden), [projects, hidden]);
  // A project the person named is shown by that name; any other folder by its own.
  const names = useMemo(() => new Map(projects.map((project) => [project.workspacePath, projectDisplayName(project)])), [projects]);
  const displayName = (path: string) => names.get(path) ?? workspaceDisplayName(path);
  const selectedProject = projects.find((project) => project.workspacePath === selectedPath);
  const alsoFolders = selectedProject ? projectExtraFolders(selectedProject) : [];
  // With both sides listed, each side's projects together, in the order the sides first appear.
  const options = useMemo(() => {
    const listed = workspaceOptions(recent, query, names);
    const places = sides?.places;
    if (!places || places.size === 0) return listed;
    const order = [...new Set(listed.filter((option) => !option.typed).map((option) => places.get(option.path) ?? ""))];
    return [...listed.filter((option) => option.typed),
      ...order.flatMap((place) => listed.filter((option) => !option.typed && (places.get(option.path) ?? "") === place))];
  }, [recent, query, names, sides?.places]);
  const activeOption = options[Math.min(active, options.length - 1)];

  function close() {
    setOpen(false);
    setQuery("");
    setActive(0);
    setConfirming(undefined);
    setBrowseError(undefined);
  }

  useDismissablePopover(rootRef, open, close);
  // Under the composer, it opens where there is room, as the composer's other
  // menus do, and scrolls past it (a long list of projects was cut at the
  // window's top in a release check).
  const placement = useComposerPopoverPosition(rootRef, open && look === "chip", 380);

  function choose(path: string) {
    const normalized = path.trim();
    if (!validAgentWorkspacePath(normalized)) return;
    if (broadWorkspaceRoot(normalized) && confirming !== normalized) {
      // Same safety rule the shipped picker enforces, shown next to the option
      // that triggered it rather than in a form underneath everything else.
      setConfirming(normalized);
      return;
    }
    onSelect(normalized);
    close();
  }

  async function browse() {
    setBrowseError(undefined);
    setBrowsing(true);
    try {
      const selected = await pickWorkspacePath(distro?.trim() || undefined);
      if (selected) choose(selected);
    } catch (cause) {
      setBrowseError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBrowsing(false);
    }
  }

  function onKeyDown(event: React.KeyboardEvent) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (options.length === 0) return;
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive((current) => (current + step + options.length) % options.length);
      return;
    }
    if (event.key === "Enter" && activeOption) {
      event.preventDefault();
      choose(activeOption.path);
    }
  }

  // Said only of a path being typed, not of a name filtering the list: a
  // whole one starts with / in WSL, a drive (C:\) or a share on Windows
  // (C:\ read as refused).
  const typed = query.trim();
  const invalidQuery = (/[\\/]/.test(typed) || /^[A-Za-z]:/.test(typed)) && !validAgentWorkspacePath(typed);

  const name = withoutProject?.chosen ? uiText.workspacePicker.withoutProject : selectedPath ? displayName(selectedPath) : uiText.workspacePicker.choose;
  return (
    <div className={`workspace-selector ${compact ? "compact" : ""} ${look ?? ""}`} ref={rootRef}>
      {look ? <button aria-expanded={open} aria-haspopup="listbox" className="workspace-selector-trigger" disabled={disabled} onClick={() => (open ? close() : setOpen(true))}
        title={withoutProject?.chosen ? uiText.workspacePicker.withoutProjectHelp : selectedPath} type="button">
        <Icon name="folder" size={14} />
        <span className="workspace-selector-name">{triggerName ?? name}</span>
        {/* The project's other folders go too: said beside it in the chip. */}
        {!withoutProject?.chosen && alsoFolders.length > 0 && <span className="workspace-selector-also" title={alsoFolders.join("\n")}>{uiText.workspaceHome.alsoFolders(alsoFolders.map(workspaceDisplayName))}</span>}
        <span aria-hidden="true" className="composer-config-chevron"><Icon name="chevron" size={11} /></span>
      </button> : <button
        aria-expanded={open}
        aria-haspopup="listbox"
        className="workspace-selector-trigger"
        disabled={disabled}
        onClick={() => (open ? close() : setOpen(true))}
        title={selectedPath}
        type="button"
      >
        {/* No project yet on a first run: the trigger asks for one. */}
        <span className="workspace-selector-name">{name}</span>
        {/* These spans run right to left so a long path loses its start, not
            its end; a <bdi> keeps the words' own order in them, or a path's
            leading slash is drawn at its end (seen in a build). */}
        {withoutProject?.chosen
          ? <span className="workspace-selector-path"><bdi>{uiText.workspacePicker.withoutProjectHelp}</bdi></span>
          : selectedPath && <span className="workspace-selector-path" title={selectedPath}><bdi>{selectedPath}</bdi></span>}
        {/* The project's other folders, which a conversation started here takes with it. */}
        {alsoFolders.length > 0 && <span className="workspace-selector-also" title={alsoFolders.join("\n")}>{uiText.workspaceHome.alsoFolders(alsoFolders.map(workspaceDisplayName))}</span>}
        {currentSessionPath && currentSessionPath !== selectedPath && (
          <span className="workspace-selector-note">{uiText.workspacePicker.nextSession}</span>
        )}
      </button>}

      {open && (
        <div className="workspace-selector-panel" style={look === "chip" ? placement : undefined}>
          <input
            aria-activedescendant={activeOption ? `workspace-option-${activeOption.path}` : undefined}
            aria-controls={listId}
            aria-expanded
            aria-label={uiText.workspacePicker.filterOrPath}
            autoFocus
            className="workspace-selector-input"
            onChange={(event) => {
              setQuery(event.target.value);
              setActive(0);
              setConfirming(undefined);
            }}
            onKeyDown={onKeyDown}
            placeholder={uiText.workspacePicker.filterOrPath}
            role="combobox"
            spellCheck={false}
            value={query}
          />

          {invalidQuery && <p className="workspace-selector-hint" role="alert">{uiText.workspacePicker.notAbsolute}</p>}

          <ul aria-label={uiText.workspacePicker.listLabel} className="workspace-selector-list" id={listId} role="listbox">
            {withoutProject && !query.trim() && (
              <li>
                <button aria-selected={withoutProject.chosen} className={`workspace-selector-option without-project ${withoutProject.chosen ? "selected" : ""}`}
                  onClick={() => { withoutProject.onChoose(); close(); }} role="option" type="button">
                  <span className="workspace-selector-option-name">{uiText.workspacePicker.withoutProject}</span>
                  <span className="workspace-selector-option-path"><bdi>{uiText.workspacePicker.withoutProjectHelp}</bdi></span>
                </button>
              </li>
            )}
            {options.map((option, index) => {
              const place = option.typed ? undefined : sides?.places.get(option.path);
              const previous = index > 0 && !options[index - 1].typed ? sides?.places.get(options[index - 1].path) : undefined;
              return <Fragment key={option.path}>
              {place && place !== previous && <li className="workspace-selector-group" role="presentation">{place}</li>}
              <li>
                <button
                  aria-selected={!withoutProject?.chosen && option.path === selectedPath}
                  className={`workspace-selector-option ${index === active ? "active" : ""} ${!withoutProject?.chosen && option.path === selectedPath ? "selected" : ""}`}
                  id={`workspace-option-${option.path}`}
                  onClick={() => choose(option.path)}
                  onPointerEnter={() => setActive(index)}
                  role="option"
                  type="button"
                >
                  <span className="workspace-selector-option-name">
                    {option.typed ? uiText.workspacePicker.useTyped(workspaceDisplayName(option.path)) : displayName(option.path)}
                  </span>
                  {/* The path is the part that disambiguates two checkouts with
                      the same folder name, so it stays readable rather than
                      being dropped to a tooltip; cut from its start, in its
                      own order (the <bdi>, as in the trigger). */}
                  <span className="workspace-selector-option-path" title={option.path}><bdi>{option.path}</bdi></span>
                </button>
                {/* Out of this list only: the project and its conversations stay. */}
                {!option.typed && <button aria-label={uiText.workspacePicker.forget(displayName(option.path))} className="workspace-selector-forget" onClick={(event) => {
                  event.stopPropagation();
                  setHidden((current) => hideRecent(current, option.path, Date.now(), storage()));
                  setActive(0);
                }} title={uiText.workspacePicker.forgetHint} type="button"><Icon name="close" size={13} /></button>}
                {confirming === option.path && (
                  <div className="workspace-selector-confirm" role="alert">
                    <strong>{uiText.workspacePicker.broadRootTitle}</strong>
                    <span>{uiText.workspacePicker.broadRootWarning}</span>
                    <button className="button danger compact" onClick={() => choose(option.path)} type="button">
                      {uiText.workspacePicker.useWorkspace}
                    </button>
                  </div>
                )}
              </li>
              </Fragment>;
            })}
            {options.length === 0 && (query.trim() || !withoutProject) && <li className="workspace-selector-empty">{uiText.workspacePicker.noMatches}</li>}
            {emptyNote && options.length === 0 && withoutProject && !query.trim() && <li className="workspace-selector-empty">{emptyNote}</li>}
          </ul>

          {/* A broad root opened with Browse is not in the list to confirm beside:
              it is confirmed here (a drive opened on Windows did nothing). */}
          {confirming && !options.some((option) => option.path === confirming) && (
            <div className="workspace-selector-confirm" role="alert">
              <strong>{uiText.workspacePicker.broadRootTitle}</strong>
              <span><bdi>{confirming}</bdi></span>
              <span>{uiText.workspacePicker.broadRootWarning}</span>
              <button className="button danger compact" onClick={() => choose(confirming)} type="button">
                {uiText.workspacePicker.useWorkspace}
              </button>
            </div>
          )}

          {browseError && <p className="workspace-selector-hint" role="alert">{browseError}</p>}

          <div className="workspace-selector-actions">
            {onNewProject
              ? <button className="workspace-selector-action new-project" onClick={() => { close(); onNewProject(); }} type="button">
                <Icon name="plus" size={13} />{uiText.workspaceHome.newProject.title}
              </button>
              : <button className="workspace-selector-action" disabled={browsing} onClick={() => void browse()} type="button">
                {browsing ? uiText.workspacePicker.opening : uiText.workspacePicker.browse}
              </button>}
            {onManageWorktrees && <button className="workspace-selector-action" onClick={() => { close(); onManageWorktrees(); }} type="button">
              {uiText.workspacePicker.manageWorktrees}
            </button>}
          </div>
        </div>
      )}

      {currentSessionPath && (
        <p className="workspace-selector-lock" title={currentSessionPath}>
          {uiText.workspacePicker.currentSession}: <strong>{displayName(currentSessionPath)}</strong>
        </p>
      )}
    </div>
  );
}
