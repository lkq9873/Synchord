import { useEffect, useRef, useState } from "react";
import type { SessionSkill } from "./generated/SessionSkill";
import type { SessionSkills } from "./generated/SessionSkills";
import type { SkillInvocation } from "./generated/SkillInvocation";
import { useUiText } from "./locale";
import { callAgentd } from "./rpc";

/** Only a leading, catalog-resolved token is an invocation. Mentions in prose
 * and historical plain text never acquire a skill badge retroactively. */
export function skillDraft(prompt: string, selected: SessionSkill | undefined, catalog: SessionSkills | undefined) {
  if (selected) return { prompt, skill: selected };
  const token = /^[/\$]([^\s]+)(?:\s+([\s\S]*))?$/.exec(prompt.trim());
  const matches = token ? catalog?.entries.filter((entry) => entry.invocation.name === token[1]) ?? [] : [];
  return matches.length === 1 ? { prompt: token?.[2] ?? "", skill: matches[0] } : { prompt, skill: undefined };
}

/** Read only when the user opens the picker/page. Never poll, create a session,
 * or let an old conversation's result become the next one's execution menu. */
export function useSessionSkills(sessionId: string | undefined, enabled: boolean, changes = 0) {
  const [revision, setRevision] = useState(0);
  const [reading, setReading] = useState<{ key: string; data?: SessionSkills; error?: string }>();
  const request = useRef<{ key: string; promise: Promise<SessionSkills> } | undefined>(undefined);
  // `changes` counts the Agent saying its skills changed: each is read again.
  const key = JSON.stringify([sessionId, revision, changes]);
  useEffect(() => {
    if (!enabled || !sessionId) return;
    let cancelled = false;
    if (request.current?.key !== key) request.current = { key, promise: callAgentd<SessionSkills>("session.skills", { sessionId }) };
    void request.current.promise.then((data) => {
      if (data.sessionId !== sessionId || data.entries.some((entry) => entry.invocation.reference.sessionId !== sessionId)) throw new Error("The skill catalog belongs to another conversation.");
      if (!cancelled) setReading({ key, data });
    }).catch((cause: unknown) => {
      if (!cancelled) setReading({ key, error: cause instanceof Error ? cause.message : String(cause) });
    });
    return () => { cancelled = true; };
  }, [key, sessionId, enabled]);
  const current = enabled && reading?.key === key ? reading : undefined;
  return { data: current?.data, error: current?.error, loading: Boolean(enabled && sessionId && !current), refresh: () => setRevision((value) => value + 1) };
}

export function SkillBadge({ skill, onRemove }: { skill?: SkillInvocation; onRemove?: () => void }) {
  const copy = useUiText().skills;
  if (!skill) return null;
  return <span className="skill-badge" title={[copy.requested, skill.source].filter(Boolean).join("\n")}>
    <small>{skill.kind === "skill" ? copy.skill : copy.commandOrSkill}</small><strong>/{skill.name}</strong>
    {onRemove && <button aria-label={copy.remove} onClick={onRemove} type="button">×</button>}
  </span>;
}

/**
 * The words of a sent message, led by the command or skill it was sent with,
 * in bold, as it was typed. The user chose this over a badge above the bubble; the badge stays where it can still be removed, in the composer.
 */
export function SentWords({ skill, words }: { skill?: SkillInvocation; words?: string }) {
  const copy = useUiText().skills;
  if (!skill && !words) return null;
  return <p>
    {skill && <strong className="message-skill" title={[copy.requested, skill.source].filter(Boolean).join("\n")}>/{skill.name}</strong>}
    {skill && words ? " " : null}{words}
  </p>;
}

export function SessionSkillsPicker({ data, error, loading, refresh, onSelect, query = "" }: ReturnType<typeof useSessionSkills> & {
  onSelect: (entry: SessionSkill) => void;
  query?: string;
}) {
  const copy = useUiText().skills;
  const [filter, setFilter] = useState("");
  const search = (query || filter).toLocaleLowerCase();
  const entries = data?.entries.filter((s) => `${s.invocation.name} ${s.description}`.toLocaleLowerCase().includes(search)) ?? [];
  return <section className="session-skills-picker" aria-label={copy.title}>
    <header><strong>{copy.title}</strong><button className="button ghost compact" onClick={refresh} disabled={loading} type="button">{loading ? copy.loading : copy.refresh}</button></header>
    {error && <p role="status">{copy.failed} {error}</p>}
    {data && <>
      {!query && <input aria-label={copy.search} placeholder={copy.search} value={filter} onChange={(event) => setFilter(event.target.value)} />}
      {entries.length === 0 && <p>{copy.empty}</p>}
      <div className="session-skills-list">{entries.map((entry) => <button aria-label={`/${entry.invocation.name} ${entry.description}`} className="session-skill-option" type="button" key={entry.invocation.reference.id} onClick={() => onSelect(entry)}>
        <SkillBadge skill={entry.invocation} /><span>{entry.description}</span>{entry.invocation.source && <small className="skill-source">{entry.invocation.source}</small>}{entry.inputHint && <code>{entry.inputHint}</code>}
      </button>)}</div>
    </>}
  </section>;
}
