import { useCallback, useEffect, useRef, useState, type Dispatch, type DragEvent, type SetStateAction } from "react";

import type { BatchUpdateSessionsResponse } from "./generated/BatchUpdateSessionsResponse";
import type { CreateSidebarSectionResponse } from "./generated/CreateSidebarSectionResponse";
import type { DurableProject } from "./generated/DurableProject";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { ReorderSidebarSectionSessionsResponse } from "./generated/ReorderSidebarSectionSessionsResponse";
import type { SidebarSection } from "./generated/SidebarSection";
import type { SidebarSectionsResponse } from "./generated/SidebarSectionsResponse";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { DRAG_SECTION, DRAG_SESSIONS, MAX_BATCH, MAX_SECTIONS, placeBefore, sectionMembers, sectionNameProblem } from "./sidebarSections";

/** What one filing changes; absent parts stay as they are. */
export interface Filing {
  projectId?: string;
  sectionId?: string;
  clearSection?: boolean;
  archived?: boolean;
}

/** The service's reasons a conversation was not filed, in the person's words. */
function reasonKey(error: string): string | undefined {
  if (/durable session not found/i.test(error)) return "missing";
  if (/project not found/i.test(error)) return "project";
  if (/section not found/i.test(error)) return "section";
  if (/named twice/i.test(error)) return "twice";
  return undefined;
}

export interface FilingReport {
  done: number;
  total: number;
  failed: { sessionId: string; title: string; error: string }[];
}

/**
 * The sidebar's filing: conversations into and out of sections, under
 * another project, archived several at once; sections made, renamed, removed
 * and ordered; the conversations chosen together. Each answer the service
 * gives replaces what the sidebar holds of it; a refusal reads the state
 * again rather than guess, since another window may have filed first.
 */
export function useSidebarOrganize(state: GetDurableStateResponse | undefined, setState: Dispatch<SetStateAction<GetDurableStateResponse | undefined>>, report: (cause: unknown) => void) {
  const [chosen, setChosen] = useState<ReadonlySet<string>>(() => new Set());
  const anchor = useRef<string | undefined>(undefined);
  const [filingReport, setFilingReport] = useState<FilingReport>();

  const merge = useCallback((updated: readonly DurableSession[]) => {
    if (updated.length === 0) return;
    const byId = new Map(updated.map((session) => [session.sessionId, session]));
    setState((current) => current ? { ...current, sessions: current.sessions.map((session) => byId.get(session.sessionId) ?? session) } : current);
  }, [setState]);
  const keepSections = useCallback((sections: SidebarSection[], emptied?: string) => {
    setState((current) => current ? {
      ...current,
      sections,
      sessions: emptied === undefined ? current.sessions : current.sessions.map((session) => session.sectionId === emptied ? { ...session, sectionId: undefined, sectionPosition: undefined } : session),
    } : current);
  }, [setState]);
  const reread = useCallback(() => {
    void callAgentd<GetDurableStateResponse>("state.snapshot", {}).then(setState, () => undefined);
  }, [setState]);
  const refused = useCallback((cause: unknown) => { report(cause); reread(); }, [report, reread]);

  const title = useCallback((sessionId: string) => state?.sessions.find((session) => session.sessionId === sessionId)?.title || sessionId, [state]);

  /**
   * File conversations: one through `session.update`, several through
   * `session.batchUpdate`, each with its own outcome. The ids that were
   * filed, in the order asked; undefined when the request itself failed.
   */
  const file = useCallback(async (ids: readonly string[], change: Filing): Promise<string[] | undefined> => {
    if (ids.length === 0) return [];
    try {
      if (ids.length === 1) {
        merge([await callAgentd<DurableSession>("session.update", { sessionId: ids[0], ...change })]);
        return [ids[0]];
      }
      const response = await callAgentd<BatchUpdateSessionsResponse>("session.batchUpdate", { sessionIds: ids, ...change });
      merge(response.results.flatMap((result) => result.session ? [result.session] : []));
      const failed = response.results.filter((result) => !result.succeeded);
      if (failed.length > 0) {
        setFilingReport({ done: response.results.length - failed.length, total: response.results.length, failed: failed.map((result) => ({ sessionId: result.sessionId, title: title(result.sessionId), error: result.error ?? "" })) });
      }
      return response.results.filter((result) => result.succeeded).map((result) => result.sessionId);
    } catch (cause) {
      refused(cause);
      return undefined;
    }
  }, [merge, refused, title]);

  const sections = state?.sections ?? [];
  const sessions = state?.sessions ?? [];

  async function createSection(name: string): Promise<SidebarSection | undefined> {
    try {
      const response = await callAgentd<CreateSidebarSectionResponse>("sidebar.createSection", { name: name.trim() });
      keepSections(response.sections);
      return response.section;
    } catch (cause) { refused(cause); return undefined; }
  }
  async function renameSection(sectionId: string, name: string) {
    try { keepSections((await callAgentd<SidebarSectionsResponse>("sidebar.renameSection", { sectionId, name: name.trim() })).sections); } catch (cause) { refused(cause); }
  }
  async function removeSection(sectionId: string) {
    try { keepSections((await callAgentd<SidebarSectionsResponse>("sidebar.deleteSection", { sectionId })).sections, sectionId); } catch (cause) { refused(cause); }
  }
  /** Put a section before another, or last; the order goes to the service whole. */
  async function placeSection(sectionId: string, before?: string) {
    const order = [...sections].sort((left, right) => left.position - right.position).map((section) => section.id);
    const next = placeBefore(order, [sectionId], before);
    if (next.join() === order.join()) return;
    try { keepSections((await callAgentd<SidebarSectionsResponse>("sidebar.reorderSections", { sectionIds: next })).sections); } catch (cause) { refused(cause); }
  }
  function shiftSection(sectionId: string, by: -1 | 1) {
    const order = [...sections].sort((left, right) => left.position - right.position).map((section) => section.id);
    const index = order.indexOf(sectionId);
    if (index < 0 || index + by < 0 || index + by >= order.length) return;
    void placeSection(sectionId, by < 0 ? order[index - 1] : order[index + 2]);
  }
  /**
   * Into a section, before `before` when given: those from elsewhere are filed
   * first (the service appends them in the order named), then the section's
   * order is set whole.
   */
  async function intoSection(sectionId: string, ids: readonly string[], before?: string) {
    const members = sectionMembers(sessions, sectionId);
    const arriving = ids.filter((id) => !members.includes(id));
    const arrived = await file(arriving, { sectionId });
    if (arrived === undefined) return;
    const now = [...members, ...arrived];
    const moving = ids.filter((id) => now.includes(id));
    const next = placeBefore(now, moving, before);
    if (next.join() === now.join()) return;
    try {
      merge((await callAgentd<ReorderSidebarSectionSessionsResponse>("sidebar.reorderSectionSessions", { sectionId, sessionIds: next })).sessions);
    } catch (cause) { refused(cause); }
  }
  function shiftInSection(sessionId: string, by: -1 | 1) {
    const sectionId = sessions.find((session) => session.sessionId === sessionId)?.sectionId;
    if (sectionId === undefined) return;
    const members = sectionMembers(sessions, sectionId);
    const index = members.indexOf(sessionId);
    if (index < 0 || index + by < 0 || index + by >= members.length) return;
    void intoSection(sectionId, [sessionId], by < 0 ? members[index - 1] : members[index + 2]);
  }

  /** Choose with Ctrl or Cmd (one more), Shift (the run from the last chosen); `order` is the rows as drawn. */
  function choose(sessionId: string, range: boolean, order: readonly string[]) {
    // Read now: the update runs after the anchor below has moved on.
    const previous = anchor.current;
    setChosen((current) => {
      const next = new Set(current);
      const from = previous === undefined ? -1 : order.indexOf(previous);
      const to = order.indexOf(sessionId);
      if (range && from >= 0 && to >= 0) {
        for (const id of order.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(id);
      } else if (next.has(sessionId)) next.delete(sessionId);
      else next.add(sessionId);
      return next;
    });
    anchor.current = sessionId;
  }
  function clearChoice() {
    setChosen(new Set());
    anchor.current = undefined;
  }
  /** After a batch, those it could not file stay chosen, to try again or put away. */
  function keepChosen(ids: readonly string[]) {
    setChosen(new Set(ids));
    if (ids.length === 0) anchor.current = undefined;
  }
  // A conversation no longer saved is no longer chosen.
  useEffect(() => {
    setChosen((current) => {
      const saved = new Set(sessions.map((session) => session.sessionId));
      const kept = [...current].filter((id) => saved.has(id));
      return kept.length === current.size ? current : new Set(kept);
    });
  }, [sessions]);

  return {
    sections, chosen, choose, clearChoice, keepChosen, file, filingReport, dismissReport: () => setFilingReport(undefined),
    createSection, renameSection, removeSection, placeSection, shiftSection, intoSection, shiftInSection,
  };
}

export type SidebarOrganize = ReturnType<typeof useSidebarOrganize>;

/** The conversations a drag carries: the chosen ones when it began on one of them, else that one. */
export function dragSessions(event: DragEvent, sessionId: string, chosen: ReadonlySet<string>, order: readonly string[]) {
  const ids = chosen.has(sessionId) ? order.filter((id) => chosen.has(id)) : [sessionId];
  event.dataTransfer.effectAllowed = "move";
  event.dataTransfer.setData(DRAG_SESSIONS, JSON.stringify(ids.slice(0, MAX_BATCH)));
}

export function draggedSessions(event: DragEvent): string[] | undefined {
  const raw = event.dataTransfer.getData(DRAG_SESSIONS);
  if (!raw) return undefined;
  try {
    const ids: unknown = JSON.parse(raw);
    return Array.isArray(ids) && ids.every((id) => typeof id === "string") ? ids : undefined;
  } catch { return undefined; }
}

export const carries = (event: DragEvent, type: typeof DRAG_SESSIONS | typeof DRAG_SECTION) => Array.from(event.dataTransfer.types).includes(type);

/**
 * Where a conversation can be filed, in place of the row menu's own items
 * (or above the selection bar): each section, a new one, out of its section;
 * or each project. The current place is marked and does nothing.
 */
export function FilingChoices({ kind, sections, projects, currentSection, currentProject, projectName, onSection, onNewSection, onLeaveSection, onProject, onBack }: {
  kind: "section" | "project";
  sections: readonly SidebarSection[];
  projects: readonly DurableProject[];
  currentSection?: string;
  currentProject?: string;
  projectName: (project: DurableProject) => string;
  onSection: (sectionId: string) => void;
  onNewSection: () => void;
  onLeaveSection?: () => void;
  onProject: (projectId: string) => void;
  onBack?: () => void;
}) {
  const text = useUiText().sidebar;
  const ordered = [...sections].sort((left, right) => left.position - right.position);
  return <div className="filing-choices" role="group" aria-label={kind === "section" ? text.moveToSection : text.moveToProject}>
    {onBack && <button aria-label={text.back} className="filing-back" onClick={onBack} title={text.back} type="button"><Icon name="chevron" size={12} /><span>{kind === "section" ? text.moveToSection : text.moveToProject}</span></button>}
    {kind === "section" ? <>
      {ordered.map((section) => <button aria-current={section.id === currentSection || undefined} disabled={section.id === currentSection} key={section.id} onClick={() => onSection(section.id)} type="button">
        <Icon name="tray" size={13} /><span>{section.name}</span>{section.id === currentSection && <Icon name="check" size={13} />}
      </button>)}
      {ordered.length > 0 && <hr />}
      <button disabled={sections.length >= MAX_SECTIONS} onClick={onNewSection} title={sections.length >= MAX_SECTIONS ? text.full(MAX_SECTIONS) : undefined} type="button"><Icon name="plus" size={13} /><span>{text.newSection}</span></button>
      {onLeaveSection && <button onClick={onLeaveSection} type="button"><Icon name="close" size={13} /><span>{text.leaveSection}</span></button>}
    </> : projects.map((project) => <button aria-current={project.workspaceRoot === currentProject || undefined} disabled={project.workspaceRoot === currentProject} key={project.workspaceRoot} onClick={() => onProject(project.workspaceRoot)} title={project.workspacePath} type="button">
      <Icon name="folder" size={13} /><span>{projectName(project)}</span>{project.workspaceRoot === currentProject && <Icon name="check" size={13} />}
    </button>)}
  </div>;
}

/** A section's name, new or changed, held to the service's bounds before it is asked. */
export function SectionNameDialog({ section, sections, onSave, onClose }: {
  section?: SidebarSection;
  sections: readonly SidebarSection[];
  onSave: (name: string) => void;
  onClose: () => void;
}) {
  const text = useUiText().sidebar;
  const [name, setName] = useState(section?.name ?? "");
  const [tried, setTried] = useState(false);
  const ref = useModalBehavior(true, onClose);
  const problem = sectionNameProblem(name, sections, section?.id);
  const save = () => { setTried(true); if (!problem) onSave(name.trim()); };
  return <div className="dialog-backdrop" role="presentation" onClick={onClose}>
    <div aria-labelledby="section-name-title" aria-modal="true" className="approval-dialog section-name-dialog" ref={ref} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
      <h2 id="section-name-title">{section ? text.renameTitle : text.createTitle}</h2>
      <label className="compact-field">
        <span>{text.name}</span>
        <input autoFocus onChange={(event) => setName(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") save(); }} placeholder={text.namePlaceholder} value={name} />
      </label>
      {tried && problem && <p className="section-name-problem" role="alert">{problem === "empty" ? text.nameEmpty : problem === "long" ? text.nameLong : text.nameTaken}</p>}
      <div className="approval-actions">
        <button className="button primary" onClick={save} type="button">{section ? text.save : text.create}</button>
        <button className="button ghost" onClick={onClose} type="button">{text.cancel}</button>
      </div>
    </div>
  </div>;
}

export function RemoveSectionDialog({ section, count, onRemove, onClose }: { section: SidebarSection; count: number; onRemove: () => void; onClose: () => void }) {
  const text = useUiText().sidebar;
  const ref = useModalBehavior(true, onClose);
  return <div className="dialog-backdrop" role="presentation" onClick={onClose}>
    <div aria-labelledby="section-remove-title" aria-modal="true" className="approval-dialog" ref={ref} role="alertdialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
      <h2 id="section-remove-title">{text.removeTitle(section.name)}</h2>
      <p>{text.removeBody(count)}</p>
      <div className="approval-actions">
        <button className="button danger" onClick={onRemove} type="button">{text.removeConfirm}</button>
        <button className="button ghost" onClick={onClose} type="button">{text.cancel}</button>
      </div>
    </div>
  </div>;
}

/**
 * The chosen conversations' bar at the foot of the list: how many, where
 * they can go together, Archive, and clearing the choice. Past the service's
 * batch bound it says so instead of asking.
 */
export function ChosenBar({ count, sections, projects, projectName, onSection, onNewSection, onLeaveSection, onProject, onArchive, onClear }: {
  count: number;
  sections: readonly SidebarSection[];
  projects: readonly DurableProject[];
  projectName: (project: DurableProject) => string;
  onSection: (sectionId: string) => void;
  onNewSection: () => void;
  onLeaveSection?: () => void;
  onProject: (projectId: string) => void;
  onArchive: () => void;
  onClear: () => void;
}) {
  const text = useUiText().sidebar;
  const [open, setOpen] = useState<"section" | "project">();
  const tooMany = count > MAX_BATCH;
  useEffect(() => {
    // Escape puts the choices away, then the choice -- not while a dialog has it.
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || document.querySelector("[aria-modal='true']")) return;
      if (open) setOpen(undefined); else onClear();
    };
    globalThis.addEventListener("keydown", key);
    return () => globalThis.removeEventListener("keydown", key);
  }, [open, onClear]);
  const done = (act: () => void) => () => { setOpen(undefined); act(); };
  return <div className="chosen-bar" role="toolbar" aria-label={text.selected(count)}>
    {open && <div className="chosen-bar-choices">
      <FilingChoices kind={open} onLeaveSection={onLeaveSection && done(onLeaveSection)} onNewSection={done(onNewSection)}
        onProject={(id) => { setOpen(undefined); onProject(id); }} onSection={(id) => { setOpen(undefined); onSection(id); }}
        projectName={projectName} projects={projects} sections={sections} />
    </div>}
    <div className="chosen-bar-top">
      <strong>{text.selected(count)}</strong>
      <button aria-label={text.clearSelection} className="icon-button small" onClick={onClear} title={text.clearSelection} type="button"><Icon name="close" size={13} /></button>
    </div>
    {tooMany ? <p className="chosen-bar-note">{text.tooMany(MAX_BATCH)}</p> : <div className="chosen-bar-actions">
      <button aria-expanded={open === "section"} className="text-button" onClick={() => setOpen(open === "section" ? undefined : "section")} type="button"><Icon name="tray" size={13} /><span>{text.moveToSection}</span></button>
      <button aria-expanded={open === "project"} className="text-button" onClick={() => setOpen(open === "project" ? undefined : "project")} type="button"><Icon name="folder" size={13} /><span>{text.moveToProject}</span></button>
      <button className="text-button" onClick={onArchive} type="button">{text.archive}</button>
    </div>}
  </div>;
}

/** What a batch could not file, each one named with why, until put away. */
export function FilingNotice({ report, onDismiss }: { report: FilingReport; onDismiss: () => void }) {
  const text = useUiText().sidebar;
  return <div className="filing-notice" role="status">
    <p>{text.filed(report.done, report.total)}</p>
    <ul>{report.failed.map((failure) => {
      const key = reasonKey(failure.error);
      return <li key={failure.sessionId}>{text.notFiled(failure.title, key ? text.reasons[key] ?? failure.error : failure.error)}</li>;
    })}</ul>
    <button className="text-button" onClick={onDismiss} type="button">{text.dismiss}</button>
  </div>;
}
