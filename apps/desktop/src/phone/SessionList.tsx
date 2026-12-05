import { useMemo, useState } from "react";

import { AgentAvatar } from "../AgentIdentity";
import { Icon } from "../Icon";
import { useLocale, useUiText } from "../locale";
import type { PhonePending, PhoneSessionSummary, PhoneState } from "../phoneContract";
import { sinceWords } from "../relativeTime";
import type { Gateway } from "./gateway";
import { WorkflowList } from "./WorkflowList";

/** A folder's own name, from either kind of path. */
export function folderName(path: string): string {
  return path.split(/[\\/]+/).filter(Boolean).at(-1) ?? path;
}

export function SessionList({ state, pending, connection, workflows, onOpen, onSettings, onNew }: {
  state?: PhoneState;
  pending: PhonePending[];
  /** Why the list may be out of date, if it is. */
  connection?: string;
  /** The computer's Synchord tells of its workflows; with what their Stop needs. */
  workflows?: { gateway: Pick<Gateway, "rpc">; operations: boolean };
  onOpen: (sessionId: string) => void;
  onSettings: () => void;
  /** A new conversation, when the computer takes this phone's actions. */
  onNew?: () => void;
}) {
  const text = useUiText().phone;
  const locale = useLocale();
  const [archived, setArchived] = useState(false);
  const catalog = state?.catalog;
  const projects = useMemo(() => new Map((catalog?.projects ?? []).map((project) => [project.workspaceRoot, project])), [catalog]);
  const sessions = (catalog?.sessions ?? []).filter((session) => archived || !session.archived);
  const waiting = pending.length;
  const firstWaiting = pending[0]?.request.sessionId;

  return (
    <>
      <header className="phone-header">
        <h1>{text.list.title}</h1>
        {onNew && <button aria-label={text.create.open} className="phone-icon-button phone-new" onClick={onNew} type="button"><Icon name="plus" size={20} /></button>}
        <button aria-label={text.settings.open} className="phone-icon-button" onClick={onSettings} type="button"><Icon name="settings" size={18} /></button>
      </header>
      {connection && <p className="phone-connection" role="status">{connection}</p>}
      <main className="phone-list">
        {waiting > 0 && firstWaiting && <button className="phone-waiting" onClick={() => onOpen(firstWaiting)} type="button">
          <Icon name="shield" size={16} /><span>{text.pending.count(waiting)}</span>
        </button>}
        {workflows && state && <WorkflowList catalog={catalog} gateway={workflows.gateway} onOpen={onOpen} operations={workflows.operations} workflows={state.workflows} />}
        {!catalog ? <p className="phone-muted phone-centered">{text.list.waitingFor}</p>
          : sessions.length === 0 ? <p className="phone-muted phone-centered">{text.list.empty}</p>
          : <ul className="phone-sessions">{sessions.map((session) => (
            <li key={session.sessionId}>
              <SessionRow
                locale={locale}
                project={projects.get(session.workspaceRoot)?.workspacePath ?? session.workspacePath}
                session={session}
                onOpen={() => onOpen(session.sessionId)}
              />
            </li>
          ))}</ul>}
        {catalog && catalog.sessions.some((session) => session.archived) && (
          <button className="button ghost phone-wide" onClick={() => setArchived(!archived)} type="button">{archived ? text.list.hideArchived : text.list.showArchived}</button>
        )}
      </main>
    </>
  );
}

function SessionRow({ session, project, locale, onOpen }: { session: PhoneSessionSummary; project: string; locale: string; onOpen: () => void }) {
  const text = useUiText().phone.list;
  const waiting = session.pending.approvals + session.pending.inputs;
  const status = waiting > 0 ? text.needsYou(waiting)
    : session.activeTurnId ? text.working
    : session.live === true ? text.idle
    : session.live === false ? text.notRunning
    : text.unknown;
  const tone = waiting > 0 ? "waiting" : session.activeTurnId ? "working" : "quiet";
  return (
    <button className={`phone-session ${tone}`} onClick={onOpen} type="button">
      <AgentAvatar agent={session.agent} className="phone-session-avatar" size={30} />
      <span className="phone-session-text">
        <strong>{session.title || text.untitled}</strong>
        <small>{folderName(project)}{session.archived ? ` · ${text.archived}` : ""}</small>
      </span>
      <span className="phone-session-side">
        <span className={`phone-status ${tone}`}>{status}</span>
        <small>{sinceWords(locale, session.updatedAtUnixMs)}</small>
      </span>
    </button>
  );
}
