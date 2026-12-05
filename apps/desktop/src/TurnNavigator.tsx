import { useState, type RefObject } from "react";
import { useUiText } from "./locale";

export interface NavigableTurn {
  turnId: string;
  prompt: string;
  assistantText: string;
  status?: string;
  running: boolean;
}

/**
 * Fewer turns than this, or a conversation that fits its view, has nothing to
 * jump between: the navigator is not drawn, or not shown (after Codex Desktop).
 */
export const NAVIGABLE_TURNS = 3;

/** A preview reads as text: Markdown's marks are left out, their words kept. */
function plain(value: string): string {
  return value
    .replace(/```[^\n]*\n?([\s\S]*?)```/g, "$1")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/(\*\*|__)(.+?)\1/g, "$2")
    .replace(/`([^`\n]+)`/g, "$1")
    .replace(/^[ \t]{0,3}(#{1,6}|>|[-*+]|\d+\.)[ \t]+/gm, "");
}

function boundedPreview(value: string, fallback: string): string {
  const normalized = plain(value).replace(/\s+/g, " ").trim();
  if (!normalized) return fallback;
  return normalized.length > 140 ? `${normalized.slice(0, 139)}…` : normalized;
}

export function turnPreview(turn: NavigableTurn, labels = { empty: "Empty prompt", working: "Agent is working…", none: "No text response" }): { prompt: string; response: string } {
  return {
    prompt: boundedPreview(turn.prompt, labels.empty),
    response: boundedPreview(turn.assistantText, turn.running ? labels.working : labels.none),
  };
}

/**
 * One short line a turn at the conversation's left edge, as Codex Desktop
 * draws them: out of sight until the pointer comes to that edge (or a key
 * reaches a line), then a card with the turn's prompt and the start of its
 * answer beside the line pointed at. A turn's state is in its line's shape,
 * not only its colour: broken when it failed, dotted when it was stopped,
 * pulsing while it runs.
 */
export function TurnNavigator({ activeTurnId, onNavigate, scroller, turns }: {
  activeTurnId?: string;
  onNavigate: (turnId: string, index: number) => void;
  /** The transcript's scroller: lines are shown only when it has more than its view. */
  scroller?: RefObject<HTMLElement | null>;
  turns: NavigableTurn[];
}) {
  const [revealed, setRevealed] = useState(false);
  const [hovered, setHovered] = useState<{ index: number; top: number }>();
  const copy = useUiText();
  const text = copy.workbench;
  if (turns.length < NAVIGABLE_TURNS) return null;
  const overflows = () => {
    const element = scroller?.current;
    return !element || element.scrollHeight > element.clientHeight + 4;
  };
  const point = (index: number, item: HTMLElement) => {
    const nav = item.closest(".turn-navigator")?.getBoundingClientRect();
    const box = item.getBoundingClientRect();
    if (nav) setHovered({ index, top: box.top + box.height / 2 - nav.top });
  };
  return (
    <nav aria-label={text.conversationTurns} className={`turn-navigator${revealed ? " revealed" : ""}`}>
      <div className="turn-navigator-rail" onPointerEnter={() => setRevealed(overflows())} onPointerLeave={() => { setRevealed(false); setHovered(undefined); }}>
        <div className="turn-navigator-list">
          {turns.map((turn, index) => {
            const preview = turnPreview(turn, text.turnPreview);
            const state = turn.running ? "running" : turn.status ?? "waiting";
            return (
              <button
                aria-label={text.jumpToTurn(index + 1, preview.prompt)}
                aria-description={`${preview.prompt}. ${preview.response}`}
                aria-current={turn.turnId === activeTurnId ? "step" : undefined}
                className={`turn-navigator-item ${state} ${turn.turnId === activeTurnId ? "active" : ""}`}
                key={turn.turnId}
                onBlur={() => setHovered(undefined)}
                onClick={() => onNavigate(turn.turnId, index)}
                // A key reaching a line shows it, whether or not the pointer did.
                onFocus={(event) => point(index, event.currentTarget)}
                onPointerEnter={(event) => { if (revealed) point(index, event.currentTarget); }}
                onPointerLeave={() => setHovered(undefined)}
                type="button"
              />
            );
          })}
        </div>
      </div>
      {hovered && (() => {
        const turn = turns[hovered.index];
        const preview = turnPreview(turn, text.turnPreview);
        const state = turn.running ? "running" : turn.status;
        const said = state === "running" || state === "failed" || state === "cancelled" ? copy.turnStatus[state] : undefined;
        // Kept inside the navigator's height, so a card for a line near either end is whole.
        return <span className="turn-navigator-preview" role="tooltip" style={{ top: `clamp(52px, ${hovered.top}px, calc(100% - 52px))` }}>
          <span className="turn-navigator-preview-head">
            <strong>{preview.prompt}</strong>
            <small>{said ? `${text.turn(hovered.index + 1)} · ${said}` : text.turn(hovered.index + 1)}</small>
          </span>
          <span className="turn-navigator-preview-answer">{preview.response}</span>
        </span>;
      })()}
    </nav>
  );
}
