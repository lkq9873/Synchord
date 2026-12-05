import type { DurableProject } from "./generated/DurableProject";
import type { DurableSession } from "./generated/DurableSession";
import type { GetDurableStateResponse } from "./generated/GetDurableStateResponse";
import type { SidebarSection } from "./generated/SidebarSection";

/**
 * The sidebar's own sections: sections the person
 * makes, in the order they put them, each holding conversations in the order
 * they put those; a conversation listed under another project than the one
 * it runs in; several conversations filed at once. The service keeps all of
 * it; these read it for the sidebar.
 */

/**
 * Whether the service files conversations at all. One that does names every
 * conversation's listing project; an older one names none and sends
 * no sections, and its sidebar is the folder-keyed one it always was.
 */
export function organizes(state: Pick<GetDurableStateResponse, "sections" | "sessions"> | undefined): boolean {
  return Boolean(state && (state.sections !== undefined || state.sessions.some((session) => session.projectId !== undefined)));
}

/** The folder of the project a conversation is listed under: where it runs unless it was filed elsewhere. */
export function listingPath(session: DurableSession, projects: readonly DurableProject[]): string {
  const project = session.projectId === undefined ? undefined : projects.find((candidate) => candidate.workspaceRoot === session.projectId);
  // One that chose no project lists under none until filed under one, never
  // under its own folder's name, which is Synchord's and not a project.
  return project?.workspacePath ?? (session.projectless ? NO_PROJECT : session.workspacePath);
}

/** The heading of conversations that chose no project: not a path, so no project's. */
export const NO_PROJECT = "no-project:";

export interface SectionGroup {
  section: SidebarSection;
  sessions: DurableSession[];
}

const place = (session: DurableSession) => session.sectionPosition ?? Number.MAX_SAFE_INTEGER;

/** A section's conversations in the person's order; one with no place yet after them, newest first. */
export function inSectionOrder(sessions: readonly DurableSession[]): DurableSession[] {
  return [...sessions].sort((left, right) => place(left) - place(right) || right.updatedAtUnixMs - left.updatedAtUnixMs);
}

/**
 * The sections in their order with the conversations each holds, and the
 * conversations in none. A conversation naming a section the service no
 * longer lists is in none.
 */
export function splitBySection(sessions: readonly DurableSession[], sections: readonly SidebarSection[]): { sections: SectionGroup[]; rest: DurableSession[] } {
  const members = new Map(sections.map((section) => [section.id, [] as DurableSession[]]));
  const rest: DurableSession[] = [];
  for (const session of sessions) {
    const list = session.sectionId === undefined ? undefined : members.get(session.sectionId);
    if (list) list.push(session);
    else rest.push(session);
  }
  return {
    sections: [...sections].sort((left, right) => left.position - right.position)
      .map((section) => ({ section, sessions: inSectionOrder(members.get(section.id) ?? []) })),
    rest,
  };
}

/**
 * `ids` with `moving` taken out and put back, in their own order, before
 * `before` -- at the end when it is absent. Dropped on one of the moving
 * themselves, nothing moves. The service takes a section's or the sections'
 * order only whole, so this is always the whole list.
 */
export function placeBefore(ids: readonly string[], moving: readonly string[], before?: string): string[] {
  const going = new Set(moving);
  if (before !== undefined && going.has(before)) return [...ids];
  const kept = ids.filter((id) => !going.has(id));
  const at = before === undefined ? -1 : kept.indexOf(before);
  const index = at < 0 ? kept.length : at;
  return [...kept.slice(0, index), ...moving.filter((id) => ids.includes(id)), ...kept.slice(index)];
}

/** Every conversation of a section, archived ones included, in its order: what a reorder must name. */
export function sectionMembers(sessions: readonly DurableSession[], sectionId: string): string[] {
  return inSectionOrder(sessions.filter((session) => session.sectionId === sectionId)).map((session) => session.sessionId);
}

/** The service's bounds, said before a request rather than after its refusal. */
export const MAX_SECTIONS = 64;
export const MAX_BATCH = 50;
export const MAX_SECTION_NAME_BYTES = 128;

export function sectionNameProblem(name: string, taken: readonly SidebarSection[], except?: string): "empty" | "long" | "taken" | undefined {
  const trimmed = name.trim();
  if (!trimmed) return "empty";
  if (new TextEncoder().encode(trimmed).length > MAX_SECTION_NAME_BYTES) return "long";
  // The service allows two of one name; two headings reading alike is the person's slip, said once.
  if (taken.some((section) => section.id !== except && section.name.trim() === trimmed)) return "taken";
  return undefined;
}

/** A drag's own type, so a file or another list's row dropped here is not taken for a conversation. */
export const DRAG_SESSIONS = "application/x-synchord-sessions";
export const DRAG_SECTION = "application/x-synchord-section";
