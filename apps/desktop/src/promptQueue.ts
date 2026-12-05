import type { QueuedPrompt } from "./generated/QueuedPrompt";
import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { StartTurnResponse } from "./generated/StartTurnResponse";
import { canSteerTurn } from "./turnSteering";

/** What pressing Enter in the composer does right now. */
export type ComposerSubmit = "send" | "steer" | "queue";

/**
 * Sending while a turn runs used to be impossible for four of the five Agents:
 * every adapter refuses a second concurrent turn, so the composer disabled
 * itself and the message had to wait in the user's head.
 *
 * Steering wins when the Agent process offers it, because the message reaches
 * the turn that is running rather than the one after it. Everything else
 * queues, which needs nothing from the Agent at all — that is why it is the
 * path Antigravity can have.
 */
export function composerSubmit(
  snapshot: SessionSnapshot | undefined,
  turn: StartTurnResponse | undefined,
): ComposerSubmit {
  if (!turn) return "send";
  return canSteerTurn(snapshot, turn) ? "steer" : "queue";
}

/**
 * Whether a completed turn should be followed by draining the queue.
 *
 * Only a turn that ended on its own. Stop means stop: a user who interrupted
 * does not want the next queued message launched a moment later, and a turn
 * that failed is usually one whose follow-ups no longer make sense. The queue
 * is kept in both cases so the text is still there to send or remove — losing
 * what someone typed is the one outcome worth avoiding.
 */
export function shouldDrainQueueAfter(status: string | undefined): boolean {
  return status === "completed";
}

/** Replace a session's queue, dropping the key entirely when it empties. */
export function withQueue(
  queues: Record<string, QueuedPrompt[]>,
  sessionId: string,
  queued: QueuedPrompt[],
): Record<string, QueuedPrompt[]> {
  const next = { ...queues };
  if (queued.length === 0) delete next[sessionId];
  else next[sessionId] = queued;
  return next;
}
