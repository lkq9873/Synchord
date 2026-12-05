/**
 * The state of one turn, in the transcript header.
 *
 * The shipped version is a bare `<span className={`turn-state ${state}`}>` whose
 * label is built in `App` by capitalising the terminal status — so `Working`,
 * `Waiting`, `Completed` and `Failed` were hardcoded English inside an otherwise
 * translated transcript, and the state itself was distinguished only by colour.
 *
 * This draws the same silhouettes the session rail uses, so a running turn looks
 * like a running session rather than teaching a second vocabulary, and takes its
 * label from the resource layer.
 */

import { StateMark, type MarkState } from "./stateMarks";

/** What `App` can observe about a turn, before any presentation decision. */
export type TurnStatus = "running" | "waiting" | "completed" | "failed" | "cancelled";

export function turnMarkState(status: TurnStatus): MarkState {
  return status;
}

export function TurnState({ label, status, title }: { label: string; status: TurnStatus; title?: string }) {
  return (
    <span className={`turn-state redesign ${status}`} title={title}>
      <StateMark state={turnMarkState(status)} />
      <span>{label}</span>
    </span>
  );
}
