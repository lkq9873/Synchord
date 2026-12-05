import { useState } from "react";

import { formatTokens } from "./contextUsage";
import { Icon } from "./Icon";
import type { ContextTokens } from "./generated/ContextTokens";
import type { SessionContextReading } from "./generated/SessionContextReading";
import { useLocale, useUiText } from "./locale";
import { safetyCheckNotes } from "./safetyChecks";
import { categoryName, categoryRows, contextShare, isEstimated, untilAutoCompact, type CategoryRow } from "./sessionContext";

/**
 * What a conversation's context holds: the share of the window in
 * use, its parts -- the Agent's own count where it gives one (Claude Code,
 * Grok Build, Antigravity), Synchord's estimate marked so where it gives
 * only the total -- how far automatic compaction is and a way to compact
 * now, then what the conversation has used. Nothing unreported is drawn as
 * zero. The parts and the conversation's usage open from one row, closed
 * each time the card opens (too much at once).
 */
export function ContextCard({ reading, agentName, busy, onCompact }: {
  reading: SessionContextReading;
  agentName: string;
  /** A turn runs: compaction waits for it. */
  busy: boolean;
  onCompact: () => void;
}) {
  const text = useUiText();
  const copy = text.contextPanel;
  const locale = useLocale();
  const share = contextShare(reading);
  const percent = share ? Math.round(share.fraction * 100) : undefined;
  const rows = categoryRows(reading);
  const window = reading.windowTokens ?? undefined;
  const estimated = isEstimated(reading);
  const left = untilAutoCompact(reading);
  const shareOf = (tokens: number | null) => tokens === null || !window ? "—" : `${(tokens / window * 100).toFixed(1)}%`;
  const name = (row: CategoryRow) => row.kind === "rest" ? copy.rest : categoryName(locale, row);
  const drawn = rows.filter((row) => (row.kind === "used" || row.kind === "rest" || row.kind === "buffer") && (row.tokens ?? 0) > 0);
  const details = groupDetails(reading);
  const compaction = compactionLine(reading, copy);
  const canCompact = reading.compactSupported && !reading.compactRefusal;
  const time = (at: number) => new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "short" }).format(at);
  const [open, setOpen] = useState(false);
  const hasDetails = rows.length > 0 || details.length > 0 || estimated || hasConversationUsage(reading) || safetyCheckNotes(locale, reading.notes).length > 0;
  return <section className="context-card">
    <div className="context-card-head">
      <strong>{copy.heading}</strong>
      {estimated && <span className="context-card-chip">{copy.estimated}</span>}
    </div>
    {share
      ? <div className="context-popover-row"><strong>{copy.used(percent ?? 0)}</strong><span>{formatTokens(share.used)} / {formatTokens(share.window)}</span></div>
      : <p className="context-popover-note">{reading.usedTokens !== null ? `${formatTokens(reading.usedTokens)} · ${copy.notReported(agentName)}` : copy.notReported(agentName)}</p>}
    {share && <div aria-hidden="true" className="context-card-bar">
      {drawn.map((row, index) => <span className={`context-card-segment ${toneOf(row, index)}`} key={row.id} style={{ width: `${(row.tokens ?? 0) / share.window * 100}%` }} />)}
    </div>}
    {hasDetails && <button aria-expanded={open} className="context-card-toggle" onClick={() => setOpen((current) => !current)} type="button">
      <span>{copy.breakdown}</span><Icon name="chevron" size={12} />
    </button>}
    {open && rows.length > 0 && <ul className="context-card-rows">
      {rows.map((row) => {
        const index = drawn.indexOf(row);
        return <li className={row.kind === "deferred" ? "is-deferred" : undefined} key={`${row.kind}:${row.id}`}>
          <span className={`context-card-dot ${row.kind === "deferred" ? "deferred" : toneOf(row, index)}`} />
          <span className="context-card-name">{name(row)}{row.kind === "deferred" && <small>（{copy.whenUsed}）</small>}</span>
          <span className="context-card-tokens">{row.tokens === null ? "—" : formatTokens(row.tokens)}</span>
          <span className="context-card-share">{row.kind === "deferred" ? "—" : shareOf(row.tokens)}</span>
        </li>;
      })}
    </ul>}
    {open && details.length > 0 && <div className="context-card-details">
      {details.map(({ kind, items }) => <details key={kind}>
        <summary><span>{copy.detailKinds[kind] ?? kind}</span><span>{items.length}</span></summary>
        <ul>{items.map((item, index) => <li key={`${item.name}:${index}`}><span title={item.detail ?? undefined}>{item.name}</span><span>{item.tokens === null ? "—" : formatTokens(item.tokens)}</span></li>)}</ul>
      </details>)}
    </div>}
    {open && estimated && <p className="context-popover-note">{copy.estimateNote(agentName)}</p>}
    {open && safetyCheckNotes(locale, reading.notes).map((line) => <p className="context-popover-note" key={line}>{line}</p>)}
    {reading.stale && reading.observedAtUnixMs !== null && <p className="context-popover-note">{copy.stale(time(reading.observedAtUnixMs))}</p>}
    {reading.unavailableReason && <p className="context-popover-note">{copy.unavailable(reading.unavailableReason)}</p>}
    {(reading.compactSupported || left !== undefined || compaction) && <div className="context-popover-row is-quiet context-card-compact">
      <span>{compaction ?? (left !== undefined ? copy.untilAutoCompact(formatTokens(left)) : reading.autoCompactEnabled === false ? copy.autoCompactOff : reading.compactRefusal ? copy.cannotCompact(reading.compactRefusal) : "")}</span>
      {reading.compactSupported && <button className="button secondary compact" disabled={busy || !canCompact} onClick={onCompact} title={busy ? copy.waitForTurn : reading.compactRefusal ?? copy.compactHint} type="button">{copy.compact}</button>}
    </div>}
    {open && <ConversationUsage agentName={agentName} reading={reading} />}
  </section>;
}

function hasConversationUsage(reading: SessionContextReading): boolean {
  return Boolean(reading.totalUsage) || Boolean(reading.lastUsage) || reading.usageGroups.length > 0 || Boolean(reading.cost) || reading.creditsMicros !== null || reading.children.length > 0;
}

/**
 * Whose the cost is. Grok Build prices each turn alone (`costUsdTicks`,
 * `grok_usage.rs`) and reports no conversation total, so with a last turn
 * and no total the cost is that turn's; Codex's and Muse Code's come with
 * their conversation's total.
 */
export function costOfLastTurn(reading: SessionContextReading): boolean {
  return Boolean(reading.cost) && !reading.totalUsage && Boolean(reading.lastUsage);
}

/** Dollars as said: cents, and a turn's fraction of a cent not rounded to nothing. */
function dollars(usd: number): string {
  return usd >= 0.01 || usd <= 0 ? usd.toFixed(2) : String(Number(usd.toPrecision(1)));
}

/** The conversation's own usage, as the Agent counts it: never added up from the parts. */
function ConversationUsage({ reading, agentName }: { reading: SessionContextReading; agentName: string }) {
  const copy = useUiText().contextPanel;
  const total = reading.totalUsage;
  const groups = reading.usageGroups;
  if (!hasConversationUsage(reading)) return null;
  const input = total ? inputLine(total, copy) : undefined;
  const output = total ? outputLine(total, copy) : undefined;
  const cost = reading.cost ? (reading.cost.partial ? copy.costPartial : copy.cost)(dollars(reading.cost.usd)) : undefined;
  const turnCost = costOfLastTurn(reading);
  const last = reading.lastUsage;
  const lastTokens = last ? last.total ?? (last.input !== null && last.output !== null ? last.input + last.output : null) : null;
  const lastLine = [lastTokens !== null ? formatTokens(lastTokens) : undefined, turnCost ? cost : undefined].filter(Boolean).join(" · ");
  return <div className="context-card-usage">
    <div className="context-popover-row"><strong>{copy.conversationUsage}</strong><small>{copy.reportedBy(agentName)}</small></div>
    {input && <div className="context-popover-row is-quiet"><span>{copy.input}</span><span>{input}</span></div>}
    {output && <div className="context-popover-row is-quiet"><span>{copy.output}</span><span>{output}</span></div>}
    {lastLine && <div className="context-popover-row is-quiet"><span>{copy.lastTurn}</span><span>{lastLine}</span></div>}
    {groups.map((group, index) => <div className="context-popover-row is-quiet" key={index}>
      <span>{[group.model, group.effort, group.speed].filter(Boolean).join(" · ") || "—"}</span>
      <span>{group.creditsMicros !== null ? copy.credits(credits(group.creditsMicros)) : formatTokens(group.tokens.total ?? 0)}</span>
    </div>)}
    {groups.length === 0 && reading.creditsMicros !== null && <div className="context-popover-row is-quiet"><span /><span>{copy.credits(credits(reading.creditsMicros))}</span></div>}
    {cost && !turnCost && <div className="context-popover-row is-quiet"><span /><span>{cost}</span></div>}
    {reading.children.length > 0 && <div className="context-popover-row is-quiet"><span>{copy.subagents(reading.children.length)}</span>
      <span>{formatTokens(reading.children.reduce((sum, child) => sum + (child.tokens.total ?? 0), 0))}</span></div>}
  </div>;
}

type Copy = ReturnType<typeof useUiText>["contextPanel"];

function inputLine(tokens: ContextTokens, copy: Copy): string | undefined {
  const input = tokens.input ?? tokens.prompt;
  if (input === null) return undefined;
  const cached = tokens.cachedInput ?? tokens.cacheRead;
  return cached && input > 0 ? `${formatTokens(input)} · ${copy.cached(formatTokens(cached), Math.round(cached / input * 100))}` : formatTokens(input);
}

function outputLine(tokens: ContextTokens, copy: Copy): string | undefined {
  if (tokens.output === null) return undefined;
  return tokens.reasoning ? `${formatTokens(tokens.output)} · ${copy.reasoning(formatTokens(tokens.reasoning))}` : formatTokens(tokens.output);
}

/** Codex's credits are micro-credits: 3,200,000 is 3.2. */
function credits(micros: number): string {
  return (micros / 1_000_000).toFixed(micros >= 10_000_000 ? 0 : 1);
}

function compactionLine(reading: SessionContextReading, copy: Copy): string | undefined {
  const compaction = reading.compaction;
  if (!compaction) return undefined;
  switch (compaction.state) {
    case "accepted":
    case "running":
      return copy.compacting;
    case "completed":
      return compaction.beforeTokens !== null && compaction.afterTokens !== null
        ? copy.compacted(formatTokens(compaction.beforeTokens), formatTokens(compaction.afterTokens))
        : copy.compactedNoCounts;
    case "failed":
      return copy.compactFailed(compaction.reason ?? compaction.state);
    // Stopped, by the person or by its conversation closing (Muse's
    // crash_inferred): said in words, not the Agent's reason.
    case "cancelled":
      return copy.compactStopped;
    default:
      return undefined;
  }
}

/** A colour per part of the bar, the same in the row that names it. */
function toneOf(row: CategoryRow, index: number): string {
  if (row.kind === "buffer") return "tone-buffer";
  if (row.kind === "free") return "tone-free";
  if (row.kind === "rest") return "tone-rest";
  return index < 0 ? "tone-none" : `tone-${index % 6}`;
}

function groupDetails(reading: SessionContextReading): { kind: string; items: SessionContextReading["details"] }[] {
  const groups = new Map<string, SessionContextReading["details"]>();
  for (const detail of reading.details) groups.set(detail.kind, [...(groups.get(detail.kind) ?? []), detail]);
  return [...groups].map(([kind, items]) => ({ kind, items }));
}
