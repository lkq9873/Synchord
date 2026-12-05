import { useState } from "react";

import type { AddProjectResponse } from "./generated/AddProjectResponse";
import type { ListFoldersResponse } from "./generated/ListFoldersResponse";
import type { DurableProject } from "./generated/DurableProject";
import type { ProjectWorktreeSetup } from "./generated/ProjectWorktreeSetup";
import type { UpdateProjectParams } from "./generated/UpdateProjectParams";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { FolderBrowser } from "./NewProjectDialog";
import { ProjectWorktrees } from "./ProjectWorktrees";
import { callAgentd, pickWorkspacePath } from "./rpc";
import { pathSide, sideName } from "./serviceSides";
import { serviceMessage } from "./serviceText";
import { broadWorkspaceRoot, projectDisplayName, projectExtraFolders, workspaceDisplayName } from "./workspacePaths";

/** agentd keeps a project's first folder and at most this many more. */
const MAX_EXTRA_FOLDERS = 32;

/**
 * A project's name and its folders (a project with
 * several folders, as Codex's desktop app has). The first folder is where
 * its conversations start and cannot be changed here: it is what the project
 * is. The others go with each new conversation; one already begun keeps the
 * folders it started with, so nothing here widens what a running Agent can
 * reach. Folders are picked through the host, which gives the Agents' paths.
 */
export function ProjectDialog({ project, distro, onClose, onPurgeClaude, onSaved }: {
  project: DurableProject;
  distro?: string;
  /** Claude Code's local data of the folder, purged in a dialog of its own; absent where Claude Code is not installed. */
  onPurgeClaude?: () => void;
  onClose: () => void;
  onSaved: (project: DurableProject) => void;
}) {
  const uiText = useUiText();
  const text = uiText.workspaceHome;
  const locale = useLocale();
  const [name, setName] = useState(() => projectDisplayName(project));
  const [extras, setExtras] = useState(() => projectExtraFolders(project));
  const [setup, setSetup] = useState<ProjectWorktreeSetup>(() => project.worktreeSetup ?? { enabled: false });
  const [picking, setPicking] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<string>();
  // Escape leaves the folder browser first, then the dialog.
  const dismiss = () => { if (browsing) setBrowsing(false); else if (!saving) onClose(); };
  const side = pathSide(project.workspacePath);
  const dialogRef = useModalBehavior(true, dismiss);
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));

  function take(picked: string) {
    if (picked === project.workspacePath || extras.includes(picked)) {
      setFailure(text.folderAlreadyThere);
      return;
    }
    if (broadWorkspaceRoot(picked) && !globalThis.confirm(uiText.workspacePicker.broadRootWarning)) return;
    setExtras((current) => [...current, picked]);
  }

  async function addFolder() {
    setFailure(undefined);
    // A project's folders are all on its own side. WSL's are browsed here in WSL's own paths, as the New project
    // card does; a Windows project's are opened in Windows'
    // dialog and kept as Windows names them, one inside WSL too.
    if (side !== "windows") {
      setBrowsing(true);
      return;
    }
    setPicking(true);
    try {
      const picked = await pickWorkspacePath(distro?.trim() || undefined, "windows", true);
      if (picked) take(picked);
    } catch (cause) {
      setFailure(said(cause));
    } finally {
      setPicking(false);
    }
  }

  async function save() {
    setFailure(undefined);
    setSaving(true);
    try {
      const params: UpdateProjectParams = {
        workspaceRoot: project.workspaceRoot,
        // A name left empty is the folder's again.
        name: name.trim() || workspaceDisplayName(project.workspacePath),
        folders: [project.workspacePath, ...extras],
        // Sent only when changed: an empty command is no setup.
        ...(JSON.stringify(setup) !== JSON.stringify(project.worktreeSetup ?? { enabled: false })
          ? { worktreeSetup: setup.command?.trim() ? { ...setup, command: setup.command.trim() } : { enabled: false } } : {}),
      };
      onSaved((await callAgentd<AddProjectResponse>("project.update", params)).project);
    } catch (cause) {
      setFailure(said(cause));
    } finally {
      setSaving(false);
    }
  }

  const folder = (path: string, note?: string) => (
    <span className="project-folder-copy"><strong>{workspaceDisplayName(path)}{note && <em>{note}</em>}</strong><small title={path}>{path}</small></span>
  );

  return (
    <div className="dialog-backdrop" role="presentation" onClick={dismiss}>
      <div aria-labelledby="project-dialog-title" aria-modal="true" className="rewind-dialog project-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        {browsing ? (
          // From the folder the project is in, since its others are often beside it.
          <FolderBrowser environment="wsl" listFolders={(_side, path) => callAgentd<ListFoldersResponse>("folder.list", path ? { path } : {})}
            onCancel={() => setBrowsing(false)} onChoose={(path) => { setBrowsing(false); take(path); }}
            start={project.workspacePath.replace(/\/[^/]+\/?$/, "") || "/"} title={uiText.workspaceHome.newProject.browseTitle(sideName(project.environment, "WSL") ?? "WSL")} titleId="project-dialog-title" />
        ) : <>
        <h2 id="project-dialog-title">{text.projectTitle}</h2>
        <label className="compact-field project-name-field">
          <span>{text.projectName}</span>
          <input autoFocus disabled={saving} maxLength={80} onChange={(event) => setName(event.target.value)} placeholder={workspaceDisplayName(project.workspacePath)} value={name} />
        </label>
        <div className="project-folders">
          <span className="project-folders-label">{text.projectFolders}</span>
          <ul aria-label={text.projectFolders}>
            <li><Icon name="folder" size={15} />{folder(project.workspacePath, text.projectStartsHere)}</li>
            {extras.map((path) => (
              <li key={path}>
                <Icon name="folder" size={15} />{folder(path)}
                <button aria-label={text.removeFolder(workspaceDisplayName(path))} className="icon-button small" disabled={saving} onClick={() => setExtras((current) => current.filter((item) => item !== path))} title={text.removeFolder(workspaceDisplayName(path))} type="button"><Icon name="close" size={13} /></button>
              </li>
            ))}
          </ul>
          <button className="button secondary compact" disabled={picking || saving || extras.length >= MAX_EXTRA_FOLDERS} onClick={() => void addFolder()} type="button"><Icon name="folderPlus" size={14} /><span>{picking ? uiText.workspacePicker.opening : text.addFolder}</span></button>
        </div>
        <p className="rewind-note">{text.projectFoldersNote}</p>
        <ProjectWorktrees disabled={saving} onChange={setSetup} value={setup} workspacePath={project.workspacePath} />
        {onPurgeClaude && <section aria-label={uiText.claudePurge.section} className="project-claude-data">
          <span className="project-folders-label">{uiText.claudePurge.section}</span>
          <div><p className="rewind-note">{uiText.claudePurge.sectionAbout}</p>
            <button className="button secondary compact" disabled={saving} onClick={onPurgeClaude} type="button">{uiText.claudePurge.open}</button></div>
        </section>}
        {failure && <p className="project-dialog-failure" role="alert">{failure}</p>}
        <div className="rewind-actions">
          <button className="button primary" disabled={saving} onClick={() => void save()} type="button">{saving ? text.savingProject : uiText.workbench.save}</button>
          <button className="button ghost" disabled={saving} onClick={onClose} type="button">{uiText.common.cancel}</button>
        </div>
        </>}
      </div>
    </div>
  );
}
