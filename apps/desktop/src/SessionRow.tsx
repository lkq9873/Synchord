/**
 * A saved-session row in the redesign shell.
 *
 * This is the first surface of the redesign that changes markup rather than
 * restyling what is there, because the two things wrong with the shipped row
 * cannot be reached from a stylesheet.
 *
 * The first is the state mark. `.session-indicator` is an empty span whose
 * meaning is carried entirely by colour, one of the five systems
 * FRONTEND_DESIGN_NOTES §2 measured with no shape or text fallback. CSS can
 * bend a span into a few shapes, but a real set of silhouettes — a ring, a
 * filled core, a warning triangle, a dashed square — wants to be drawn.
 *
 * The second is density. The subtitle was a single template string that could
 * read `Claude Code · ACP · active · approval · seq 42`, all of it at one size
 * and one weight in a rail 236px wide. Nothing is dropped here: the identity
 * that answers "which agent is this" stays on the line, the state moves to the
 * mark and its own label, and the full string — sequence number included —
 * remains as the row's title so the detail is one hover away rather than
 * competing for the same nine pixels.
 *
 * It owns no state and performs no work: every value arrives resolved and every
 * action is a callback. Session semantics stay with `agentd` and the runtime
 * that already owns them.
 */

import type { DragEvent, MouseEvent, ReactNode } from "react";

import { StateMark, type MarkState } from "./stateMarks";


/** Only what a row can actually observe. Anything richer would be a claim. */
export type SessionRowState = "approval" | "running" | "exited" | "live" | "idle" | "archived";

export interface SessionRowProps {
  avatar?: ReactNode;
  title: string;
  /** A line from the transcript that matched the search, if one did. */
  transcriptHit?: string;
  transcriptHits?: number;
  /**
   * How many prompts are waiting for this session's running turn.
   *
   * A queue is durable and per session, so a message left waiting on a session
   * the user has navigated away from had nothing to say so anywhere. Absent
   * when the queue is empty, which is almost always.
   */
  queuedPrompts?: number;
  queuedLabel?: string;
  /** Product name, plus the transport for the composed products. */
  identity: string;
  state: SessionRowState;
  stateLabel?: string;
  favorite: boolean;
  active: boolean;
  opening: boolean;
  openingLabel: string;
  /** The complete original summary, kept reachable rather than shown. */
  detail: string;
  disabled: boolean;
  menuLabel: string;
  menuOpen: boolean;
  /** Ctrl, Cmd or Shift held chooses the row instead; the caller reads the event. */
  onOpen: (event: MouseEvent<HTMLButtonElement>) => void;
  onMenu: (event: MouseEvent<HTMLButtonElement>) => void;
  /** Chosen with others for filing together, said to whoever cannot see the mark. */
  selected?: boolean;
  selectedLabel?: string;
  /**
   * Where it is listed or runs, when the heading above does not say (a
   * section's row, one filed elsewhere): said on hover, the row kept to
   * one line like every other.
   */
  place?: string;
  /** Dragged to file it; a row in a section also takes drops before it. */
  drag?: {
    onDragStart: (event: DragEvent<HTMLDivElement>) => void;
    onDragEnd: () => void;
    onDragOver?: (event: DragEvent<HTMLDivElement>) => void;
    onDragLeave?: (event: DragEvent<HTMLDivElement>) => void;
    onDrop?: (event: DragEvent<HTMLDivElement>) => void;
    before?: boolean;
  };
}

export function SessionRow(props: SessionRowProps) {
  const { title, identity, state, stateLabel, favorite, active, opening, openingLabel, transcriptHit, transcriptHits, queuedPrompts, queuedLabel } = props;

  // `live` belongs here and was missing, which is why starring a session
  // appeared to do nothing: `rowState` in App.tsx resolves to "live" for any
  // session running in the background and only reaches "idle" for one that is
  // not, so a starred session showed the live ring and never its star. Both
  // states are quiet and both keep their word in `stateLabel`, so handing the
  // mark to the star loses nothing.
  //
  // `archived` is deliberately not quiet. Archiving and starring are two
  // separate decisions the user made about one session, and the rarer of them
  // is the one worth drawing.
  const quiet = state === "idle" || state === "live";
  const markState = favorite && quiet ? "favorite" : state;

  return (
    <div
      className={`session-row saved redesign ${active ? "active" : ""} ${props.menuOpen ? "menu-open" : ""}${props.selected ? " is-chosen" : ""}${props.drag?.before ? " drop-before" : ""}`}
      data-state={state} draggable={props.drag ? true : undefined} onDragEnd={props.drag?.onDragEnd} onDragLeave={props.drag?.onDragLeave}
      onDragOver={props.drag?.onDragOver} onDragStart={props.drag?.onDragStart} onDrop={props.drag?.onDrop}>
      <button
        aria-current={active ? "page" : undefined}
        aria-busy={opening || undefined}
        className="session-open"
        disabled={props.disabled}
        onClick={props.onOpen}
        title={props.place ? `${props.detail}\n${props.place}` : props.detail}
        type="button"
      >
        <span className={`session-state ${markState}`}>
          {/* Favourite is a property of a quiet session, so it may replace that
              session's mark — but never a state the reader needs to act on. */}
          <StateMark state={markState as MarkState} />
        </span>
        {props.avatar && <span className="session-agent-avatar">{props.avatar}</span>}
        <span className="session-copy">
          <strong>{title}</strong>
          {/* What matched, so a result can be recognised without opening it.
              Absent unless the search found something in this transcript. */}
          {transcriptHit && <em className="session-hit">{transcriptHit}{transcriptHits && transcriptHits > 1 ? ` · ${transcriptHits}` : ""}</em>}
          <small>
            <span className={opening ? "session-opening-label" : "session-identity"}>{opening ? openingLabel : identity}</span>
            {!opening && stateLabel ? <em className={`session-state-word ${state}`}>{stateLabel}</em> : undefined}
            {queuedPrompts ? <em className="session-queued" title={queuedLabel}>{queuedLabel}</em> : undefined}
            {props.selected && props.selectedLabel ? <em className="session-chosen-word">{props.selectedLabel}</em> : undefined}
          </small>
        </span>
      </button>
      <div className="session-menu">
        <button aria-expanded={props.menuOpen} aria-label={props.menuLabel} className="icon-button small"
                onClick={props.onMenu} type="button">
          {/* Inlined rather than imported: Icon is a local function inside App,
              and exporting it would restructure a file the redesign is
              deliberately barely touching. */}
          <svg aria-hidden="true" focusable="false" viewBox="0 0 16 16" width="14" height="14">
            <circle cx="3.2" cy="8" r="1.35" fill="currentColor" />
            <circle cx="8" cy="8" r="1.35" fill="currentColor" />
            <circle cx="12.8" cy="8" r="1.35" fill="currentColor" />
          </svg>
        </button>
      </div>
    </div>
  );
}
