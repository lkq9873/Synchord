import { useEffect, useState } from "react";

import type { ClaudePurgeConversation } from "./generated/ClaudePurgeConversation";
import type { ClaudePurgePreview } from "./generated/ClaudePurgePreview";
import type { ClaudePurgeRun } from "./generated/ClaudePurgeRun";
import type { ClaudePurgeParams } from "./generated/ClaudePurgeParams";
import type { RunClaudePurgeParams } from "./generated/RunClaudePurgeParams";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callAgentd } from "./rpc";
import { serviceMessage } from "./serviceText";
import { workspaceDisplayName } from "./workspacePaths";

/** What Claude Code's plan would delete, as it lists it: one row a line it names (dir, file, filter, config, siblings). */
export interface PurgeItem { kind: "dir" | "file" | "filter" | "config" | "siblings"; target: string; note?: string }

/**
 * Claude Code's own plan (`claude project purge <folder> --dry-run`, as the
 * service hands it over): the targets it names, each with the line under it
 * that says what it is, and its count.
 */
export function purgeItems(text: string): { items: PurgeItem[]; count?: number } {
  const lines = text.split(/\r?\n/);
  const items: PurgeItem[] = [];
  for (const line of lines) {
    const target = /^\s*(dir|file|filter|config|siblings):\s*(.+)$/.exec(line);
    if (target) { items.push({ kind: target[1] as PurgeItem["kind"], target: target[2].trim() }); continue; }
    const said = line.trim();
    const last = items.at(-1);
    if (said && last && !last.note && /^\s{3,}/.test(line) && !said.startsWith("Dry run:")) last.note = said;
  }
  const count = /^Dry run: (\d+) /m.exec(text)?.[1];
  return { items, ...(count ? { count: Number(count) } : {}) };
}

/** The kinds of thing a plan deletes, in the order the dialog says them. */
export type PurgeGroupKind = "records" | "history" | "prompts" | "settings" | "connectors" | "other";
export interface PurgeGroup { kind: PurgeGroupKind; items: PurgeItem[]; sessions?: number; prompts?: number }
const GROUP_ORDER: readonly PurgeGroupKind[] = ["records", "history", "prompts", "settings", "connectors", "other"];

// What Claude Code 2.1.329 writes under each target of a folder's plan; a
// line it writes otherwise is read from the path, and failing that is "other".
const PER_SESSION = /^(?:file edit history|tasks|debug log) for session (\S+)$/;
const TYPED = /^(\d+) prompt\(s\) typed in this project$/;

function groupOf(item: PurgeItem): { kind: PurgeGroupKind; session?: string } {
  const note = item.note ?? "";
  if (item.kind === "filter") return { kind: "prompts" };
  if (item.kind === "config") return { kind: "settings" };
  const session = PER_SESSION.exec(note)?.[1];
  if (session) return { kind: "history", session };
  if (note === "project transcripts (.jsonl) and memory/") return { kind: "records" };
  if (note === "files saved from connectors") return { kind: "connectors" };
  if (note || item.kind === "siblings") return { kind: "other" };
  const path = item.target.replace(/\\/g, "/");
  const kept = /\/(file-history|tasks)\/([^/]+)$/.exec(path) ?? /\/(debug)\/([^/]+)\.txt$/.exec(path);
  if (kept) return { kind: "history", session: kept[2] };
  if (/\/projects\/[^/]+$/.test(path)) return { kind: "records" };
  return { kind: "other" };
}

/**
 * The plan said in plain words: a row a kind of thing (the conversations'
 * records, their checkpoints and tasks, the prompts typed here, this folder's
 * entry in the settings), each with what it counts; nothing left out, what
 * is not known going to "other".
 */
export function purgeGroups(items: readonly PurgeItem[], recordCount?: number): PurgeGroup[] {
  const groups = new Map<PurgeGroupKind, { items: PurgeItem[]; sessions: Set<string>; prompts?: number }>();
  for (const item of items) {
    const { kind, session } = groupOf(item);
    const group = groups.get(kind) ?? { items: [], sessions: new Set<string>() };
    group.items.push(item);
    if (session) group.sessions.add(session);
    const typed = kind === "prompts" ? TYPED.exec(item.note ?? "")?.[1] : undefined;
    if (typed) group.prompts = (group.prompts ?? 0) + Number(typed);
    groups.set(kind, group);
  }
  return GROUP_ORDER.flatMap((kind) => {
    const group = groups.get(kind);
    if (!group) return [];
    // The conversations' records are counted by the service (`sessionCount`): every transcript the
    // purge deletes, the ones started in a terminal too, which the plan does not list one by one.
    const sessions = kind === "records" ? recordCount : group.sessions.size > 0 ? group.sessions.size : undefined;
    return [{ kind, items: group.items,
      ...(sessions !== undefined ? { sessions } : {}),
      ...(group.prompts !== undefined ? { prompts: group.prompts } : {}) }];
  });
}

/** The folders a refusal names to purge first, each a way on (claude_project_purge.rs). */
export function subfoldersFirst(refusal: string): string[] {
  const named = /^Claude Code would also purge what was done in this folder's subfolders, and Synchord purges one folder at a time \((.+)\)\. Purge each of those folders first, then this one\. No local data was deleted\.$/s.exec(refusal);
  return named ? named[1].split(", ") : [];
}

/** The service's refusal when the plan changed after it was shown (claude_project_purge.rs). */
const STALE = "The Claude Code project purge preview changed. Preview it again before deleting local data.";

type Stage =
  | { type: "reading" }
  | { type: "refused"; message: string }
  | { type: "ready"; preview: ClaudePurgePreview; changed?: boolean }
  | { type: "purging"; preview: ClaudePurgePreview }
  | { type: "failed"; preview: ClaudePurgePreview; message: string }
  | { type: "done"; run: ClaudePurgeRun; conversations: ClaudePurgeConversation[] };

/**
 * Claude Code's local data of one folder, deleted by Claude Code itself
 * (`agent.claudePurge.preview` / `run`): its plan is read first and said in
 * plain words, its paths a click away; the Synchord conversations it ends
 * are named, each opening; the person acknowledges that nothing comes back,
 * and the service purges only if the plan is still the one shown. What it
 * refuses is said in its words. Opened from the project's dialog.
 */
export function ClaudePurgeDialog({ workspacePath, onClose, onOpenConversation, onPurged }: {
  workspacePath: string;
  onClose: () => void;
  /** Opens one of the conversations the purge ends (the dialog closes first). */
  onOpenConversation?: (sessionId: string) => void;
  /** After a purge: the conversations it ended, now read-only. */
  onPurged?: (sessionIds: string[]) => void;
}) {
  const uiText = useUiText();
  const text = uiText.claudePurge;
  const locale = useLocale();
  const [folder, setFolder] = useState(workspacePath);
  const [reading, setReading] = useState(0);
  const [stage, setStage] = useState<Stage>({ type: "reading" });
  const [acknowledged, setAcknowledged] = useState(false);
  const busy = stage.type === "purging";
  const dismiss = () => { if (!busy) onClose(); };
  const dialogRef = useModalBehavior(true, dismiss);
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));

  useEffect(() => {
    let live = true;
    const changed = reading > 0;
    setStage({ type: "reading" });
    setAcknowledged(false);
    const params: ClaudePurgeParams = { workspacePath: folder };
    callAgentd<ClaudePurgePreview>("agent.claudePurge.preview", params)
      .then((preview) => { if (live) setStage({ type: "ready", preview, ...(changed ? { changed } : {}) }); })
      .catch((cause) => { if (live) setStage({ type: "refused", message: cause instanceof Error ? cause.message : String(cause) }); });
    return () => { live = false; };
  }, [folder, reading]);

  async function purge(preview: ClaudePurgePreview) {
    setStage({ type: "purging", preview });
    try {
      const params: RunClaudePurgeParams = { workspacePath: preview.workspacePath, confirmation: preview.confirmation, confirmed: true };
      const run = await callAgentd<ClaudePurgeRun>("agent.claudePurge.run", params);
      const conversations = preview.conversations ?? [];
      setStage({ type: "done", run, conversations });
      onPurged?.(conversations.map((conversation) => conversation.sessionId));
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      // The plan changed after it was shown: it is read again and shown anew.
      if (message.replace(/^remote RPC error -?\d+: /, "") === STALE) setReading((count) => count + 1);
      else setStage({ type: "failed", preview, message: said(cause) });
    }
  }

  const name = workspaceDisplayName(folder);
  const plan = stage.type === "ready" || stage.type === "purging" || stage.type === "failed" ? stage.preview : undefined;
  const { items, count } = plan ? purgeItems(plan.text) : { items: [], count: undefined };
  const groups = purgeGroups(items, plan?.sessionCount ?? undefined);
  const ended = plan ? plan.conversations ?? [] : stage.type === "done" ? stage.conversations : [];
  const firsts = stage.type === "refused" ? subfoldersFirst(stage.message) : [];
  const open = (sessionId: string) => { if (!busy && onOpenConversation) { onClose(); onOpenConversation(sessionId); } };
  return (
    <div className="dialog-backdrop" role="presentation" onClick={dismiss}>
      <div aria-labelledby="claude-purge-title" aria-modal="true" className="approval-dialog claude-purge-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <span className="kicker">{text.kicker}</span>
        <h2 id="claude-purge-title" title={folder}>{stage.type === "done" ? text.doneTitle(name) : text.title(name)}</h2>
        {stage.type === "reading" && <p role="status">{text.reading}</p>}
        {stage.type === "refused" && <>
          <p className="claude-purge-refused" role="alert">{serviceMessage(locale, stage.message)}</p>
          {firsts.length > 0 && <ul aria-label={text.subfolders} className="claude-purge-subfolders">{firsts.map((path) => <li key={path}>
            <span title={path}>{path}</span><button className="button secondary compact" onClick={() => setFolder(path)} type="button">{text.purgeThat}</button>
          </li>)}</ul>}
        </>}
        {plan && <>
          {stage.type === "ready" && stage.changed && <p className="claude-purge-warning" role="status">{text.changed}</p>}
          <p>{text.body}</p>
          <ul aria-label={text.groupsLabel} className="claude-purge-groups">{groups.map((group) => <li data-group={group.kind} key={group.kind}>
            <strong>{text.groups[group.kind].title}</strong>
            <span>{groupDetail(text.groups, group)}</span>
          </li>)}</ul>
          {items.length > 0 && <details className="claude-purge-paths">
            <summary>{count !== undefined ? text.paths(count) : text.pathsUncounted}</summary>
            <ul aria-label={text.planLabel} className="claude-purge-plan">{items.map((item, index) => <li key={`${index}:${item.target}`}>
              <span className="claude-purge-kind">{text.kinds[item.kind]}</span>
              <code title={item.target}>{item.target}</code>
              {item.note && <small>{serviceMessage(locale, item.note)}</small>}
            </li>)}</ul>
          </details>}
          {plan.warning && <p className="claude-purge-warning" role="note">{plan.warning}</p>}
        </>}
        {ended.length > 0 && <section aria-labelledby="claude-purge-ended" className="claude-purge-ended">
          <p id="claude-purge-ended">{stage.type === "done" ? text.endedDone(ended.length) : text.ended(ended.length)}</p>
          <ul>{ended.map((conversation) => <li key={conversation.sessionId}>
            {onOpenConversation
              ? <button className="claude-purge-conversation" disabled={busy} onClick={() => open(conversation.sessionId)} title={conversation.workspacePath} type="button">{conversation.title || conversation.sessionId}</button>
              : <span title={conversation.workspacePath}>{conversation.title || conversation.sessionId}</span>}
            <small>{workspaceDisplayName(conversation.workspacePath)}</small>
          </li>)}</ul>
        </section>}
        {plan && <>
          <p className="rewind-note">{text.keeps}</p>
          <label className="dangerous-config-ack"><input checked={acknowledged} disabled={busy} onChange={(event) => setAcknowledged(event.target.checked)} type="checkbox" /><span>{text.acknowledge}</span></label>
          {stage.type === "failed" && <p className="claude-purge-refused" role="alert">{stage.message}</p>}
        </>}
        {stage.type === "done" && <>
          <p role="status">{text.done}</p>
          <pre className="worktree-setup-output">{stage.run.text.trim()}</pre>
          {stage.run.warning && <p className="claude-purge-warning" role="note">{stage.run.warning}</p>}
        </>}
        <div className="approval-actions">
          {plan && <button className="button danger" disabled={busy || !acknowledged} onClick={() => void purge(plan)} type="button">{busy ? text.purging : text.confirm}</button>}
          <button className="button ghost" disabled={busy} onClick={onClose} type="button">{stage.type === "done" ? uiText.common.close : uiText.common.cancel}</button>
        </div>
      </div>
    </div>
  );
}

type GroupText = ReturnType<typeof useUiText>["claudePurge"]["groups"];

function groupDetail(text: GroupText, group: PurgeGroup): string {
  switch (group.kind) {
    case "records": return group.sessions !== undefined ? text.records.detailCounted(group.sessions) : text.records.detail;
    case "history": return group.sessions !== undefined ? text.history.detail(group.sessions) : text.history.detailUncounted;
    case "prompts": return group.prompts !== undefined ? text.prompts.detail(group.prompts) : text.prompts.detailUncounted;
    case "settings": return text.settings.detail;
    case "connectors": return text.connectors.detail;
    case "other": return text.other.detail(group.items.length);
  }
}
