import { useEffect } from "react";

import { MenuKeys } from "./ComposerCommandMenu";
import { REFERENCE_KINDS } from "./contextMentions";
import type { ContextMentionCandidate } from "./generated/ContextMentionCandidate";
import type { ContextMentionKind } from "./generated/ContextMentionKind";
import type { FileSuggestion } from "./generated/FileSuggestion";
import { Icon, type IconName } from "./Icon";
import { useLocale, useUiText } from "./locale";

export function mentionOptionId(listId: string, index: number): string {
  return `${listId}-option-${index}`;
}

/** One row of the `@` menu: a file or folder of the workspace, or one of the Agent's own references. */
export type MentionEntry =
  | { type: "file"; suggestion: FileSuggestion }
  | { type: "reference"; candidate: ContextMentionCandidate };

/** The rows in the order they are drawn -- files, then each kind of reference -- which the keys move through. */
export function mentionEntries(suggestions: FileSuggestion[], references?: ContextMentionCandidate[]): MentionEntry[] {
  return [
    ...suggestions.map((suggestion): MentionEntry => ({ type: "file", suggestion })),
    ...REFERENCE_KINDS.flatMap((kind) => (references ?? []).filter((candidate) => candidate.kind === kind).map((candidate): MentionEntry => ({ type: "reference", candidate }))),
  ];
}

const REFERENCE_ICONS: Partial<Record<ContextMentionKind, IconName>> = { conversation: "message", terminal: "terminal", rule: "prompt" };
/** The icon a reference carries, in its row and on its chip. */
export function referenceIcon(kind: ContextMentionKind): IconName {
  return REFERENCE_ICONS[kind] ?? "file";
}

/** Antigravity's references for this mention, with the conversation sizes its service measures against. */
export interface MentionReferences {
  candidates: ContextMentionCandidate[];
  loading: boolean;
  /** Above this a past conversation is said to be large; above the most it cannot be attached. */
  warnBytes?: number;
  maxBytes?: number;
}

/**
 * The `@` menu: the workspace's files and folders for what follows the `@`,
 * one compact line each -- the name, then where it is. Where the Agent has
 * references of its own (Antigravity: its past conversations, terminals and
 * rules), each kind is a group of its own after the files, in the same menu;
 * a past conversation too large to attach is shown greyed, saying why. The
 * textarea keeps focus, so typing keeps narrowing it; App owns the keys.
 */
export function FileMentionMenu({ suggestions, loading, references, activeIndex, listId, onActivate, onChoose, onChooseReference }: {
  suggestions: FileSuggestion[];
  loading: boolean;
  references?: MentionReferences;
  activeIndex: number;
  listId: string;
  onActivate: (index: number) => void;
  onChoose: (suggestion: FileSuggestion) => void;
  onChooseReference?: (candidate: ContextMentionCandidate) => void;
}) {
  const copy = useUiText().fileMentions;
  const locale = useLocale();
  useEffect(() => {
    document.getElementById(mentionOptionId(listId, activeIndex))?.scrollIntoView?.({ block: "nearest" });
  }, [activeIndex, listId]);
  const entries = mentionEntries(suggestions, references?.candidates);
  const fileRow = (suggestion: FileSuggestion, index: number) => {
    const slash = suggestion.path.lastIndexOf("/");
    const name = suggestion.path.slice(slash + 1);
    const folder = slash > 0 ? suggestion.path.slice(0, slash) : "";
    return (
      <div
        aria-selected={index === activeIndex}
        className={`command-menu-row${index === activeIndex ? " is-active" : ""}`}
        id={mentionOptionId(listId, index)}
        key={suggestion.path}
        onClick={() => onChoose(suggestion)}
        onMouseMove={() => { if (index !== activeIndex) onActivate(index); }}
        role="option"
      >
        <span className="command-menu-name"><Icon name={suggestion.directory ? "folder" : "file"} size={13} /><strong>{name}{suggestion.directory ? "/" : ""}</strong></span>
        <span className="command-menu-summary" title={suggestion.path}>{folder}</span>
      </div>
    );
  };
  // What a reference's line says after its name: a conversation's steps and size, a terminal's last command, a rule's description.
  const detail = (candidate: ContextMentionCandidate): string => {
    const kib = candidate.sizeBytes === undefined ? undefined : Math.ceil(candidate.sizeBytes / 1024);
    if (candidate.kind === "conversation" && candidate.oversized && kib !== undefined) {
      return copy.tooLarge(kib, Math.floor((references?.maxBytes ?? 0) / 1024));
    }
    const parts = [
      candidate.kind === "conversation" && candidate.stepCount !== undefined ? copy.steps(candidate.stepCount) : undefined,
      candidate.kind === "conversation" && kib !== undefined && references?.warnBytes !== undefined && (candidate.sizeBytes ?? 0) > references.warnBytes
        ? copy.large(kib, (candidate.estimatedTokens ?? 0).toLocaleString(locale)) : undefined,
      candidate.kind === "terminal" ? candidate.lastCommand : undefined,
      candidate.kind === "rule" ? candidate.description : undefined,
    ];
    return parts.filter(Boolean).join(" · ");
  };
  const referenceRow = (candidate: ContextMentionCandidate, index: number) => {
    const off = candidate.kind === "conversation" && candidate.oversized;
    const said = detail(candidate);
    return (
      <div
        aria-disabled={off ? true : undefined}
        aria-selected={index === activeIndex}
        className={`command-menu-row${index === activeIndex ? " is-active" : ""}${off ? " is-unavailable" : ""}`}
        id={mentionOptionId(listId, index)}
        key={`${candidate.kind}:${candidate.id}`}
        onClick={() => { if (!off) onChooseReference?.(candidate); }}
        onMouseMove={() => { if (index !== activeIndex) onActivate(index); }}
        role="option"
      >
        <span className="command-menu-name"><Icon name={referenceIcon(candidate.kind)} size={13} /><strong>{candidate.label}</strong></span>
        <span className="command-menu-summary" title={said}>{said}</span>
      </div>
    );
  };
  const grouped = references !== undefined;
  const groups = grouped
    ? [{ key: "files", label: copy.title, rows: entries.map((entry, index) => ({ entry, index })).filter(({ entry }) => entry.type === "file") },
      ...REFERENCE_KINDS.map((kind) => ({ key: kind, label: copy.groups[kind], rows: entries.map((entry, index) => ({ entry, index })).filter(({ entry }) => entry.type === "reference" && entry.candidate.kind === kind) }))]
      .filter((group) => group.rows.length > 0)
    : [];
  const searching = loading || Boolean(references?.loading);
  return (
    <div className="command-menu file-mention-menu" onMouseDown={(event) => event.preventDefault()}>
      <div aria-label={grouped ? copy.titleAll : copy.title} className="command-menu-list" id={listId} role="listbox">
        {grouped
          ? groups.map((group) => (
            <div aria-labelledby={`${listId}-${group.key}`} className="command-menu-group" key={group.key} role="group">
              <div className="command-menu-group-label" id={`${listId}-${group.key}`}><span>{group.label}</span><small>{group.rows.length}</small></div>
              {group.rows.map(({ entry, index }) => entry.type === "file" ? fileRow(entry.suggestion, index) : referenceRow(entry.candidate, index))}
            </div>
          ))
          : suggestions.map(fileRow)}
        {entries.length === 0 && <p className="command-menu-empty">{searching ? copy.searching : grouped ? copy.noMatchAll : copy.noMatch}</p>}
      </div>
      <MenuKeys hints={[[["↑", "↓"], copy.move], [["Enter"], copy.insert], [["Esc"], copy.close]]} />
    </div>
  );
}
