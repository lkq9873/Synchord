import { describe, expect, it } from "vitest";

import type { QueuedPrompt } from "./generated/QueuedPrompt";
import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { StartTurnResponse } from "./generated/StartTurnResponse";
import appSource from "./App.tsx?raw";
import { composerSubmit, shouldDrainQueueAfter, withQueue } from "./promptQueue";

const snapshot = (acceptsTurnSteering: boolean): SessionSnapshot =>
  ({ acceptsTurnSteering } as unknown as SessionSnapshot);
const turn = { turnId: "t1" } as unknown as StartTurnResponse;
const entry = (id: string): QueuedPrompt =>
  ({ id, prompt: id, queuedAtUnixMs: 1 } as unknown as QueuedPrompt);

describe("what Enter does", () => {
  it("sends when nothing is running", () => {
    expect(composerSubmit(snapshot(false), undefined)).toBe("send");
    expect(composerSubmit(snapshot(true), undefined)).toBe("send");
    expect(composerSubmit(undefined, undefined)).toBe("send");
  });

  /**
   * Steering reaches the turn that is running; queueing reaches the one after
   * it. When the process offers both, the immediate one is what the user meant
   * by answering while it works.
   */
  it("steers when the process advertised steering", () => {
    expect(composerSubmit(snapshot(true), turn)).toBe("steer");
  });

  /**
   * The case that used to be a disabled textarea. Grok, Antigravity and Muse
   * cannot take a mid-turn message at all, so the queue is the only path they
   * have — and it needs nothing from the Agent.
   */
  it("queues when it cannot steer", () => {
    expect(composerSubmit(snapshot(false), turn)).toBe("queue");
    expect(composerSubmit(undefined, turn)).toBe("queue");
  });
});

describe("draining after a turn", () => {
  /** Stop means stop: an interrupted turn must not launch the next message. */
  it("only follows a turn that ended on its own", () => {
    expect(shouldDrainQueueAfter("completed")).toBe(true);
    expect(shouldDrainQueueAfter("cancelled")).toBe(false);
    expect(shouldDrainQueueAfter("failed")).toBe(false);
    expect(shouldDrainQueueAfter("running")).toBe(false);
    expect(shouldDrainQueueAfter(undefined)).toBe(false);
  });
});

/**
 * Reported in use: an Agent that could steer was offered no way to queue, and
 * the two do not compete — answering inside the running turn and answering
 * after it are different intentions, and which one the user wants is theirs to
 * say. The queue control is therefore unconditional while a turn runs, and
 * calls the enqueue path directly rather than routing through the send.
 */
describe("the queue control during a turn", () => {
  it("is not gated on the Agent being unable to steer", () => {
    // The whole running-turn action group, so the assertion does not depend on
    // where within the button the handler happens to sit.
    const group = appSource.slice(
      appSource.indexOf('<span className="turn-actions">'),
      appSource.indexOf("uiText.workbench.stop") > -1
        ? appSource.indexOf("</span>", appSource.indexOf('<span className="turn-actions">'))
        : undefined,
    );
    expect(group).toContain("uiText.workbench.queue");
    expect(group).toContain("enqueuePrompt()");
    expect(group).not.toContain('submitMode === "queue"');
  });
});

/**
 * Promoting a waiting prompt into the running turn is one `agentd` call.
 *
 * Doing it as unqueue-then-steer, or steer-then-unqueue, is how the same
 * message gets sent twice — once into this turn and again after it. That is the
 * failure this project has already paid for once, and `turn.startNextQueued`
 * exists in one piece for the same reason.
 */
describe("promoting a queued prompt", () => {
  const body = appSource.slice(
    appSource.indexOf("async function steerQueuedPrompt("),
    appSource.indexOf("async function unqueuePrompt("),
  );

  it("is a single call, never a pair", () => {
    expect(body).not.toBe("");
    expect(body).toContain('"turn.steerQueued"');
    expect(body).not.toContain('"turn.unqueue"');
    expect(body).not.toContain('"turn.steer"');
  });

  /** Nothing to promote into when no turn is running. */
  it("requires a running turn", () => {
    expect(body).toContain("!turn");
  });

  /** Offered only where the process advertised steering. */
  it("is offered from the queue only when the turn can be steered", () => {
    const card = appSource.slice(
      appSource.indexOf('className="composer-queue-item"'),
      appSource.indexOf("uiText.composer.moveQueuedUp"),
    );
    // `steerableTurn` is the running turn unless it is a background-task reply.
    expect(card).toContain("canSteerTurn(session?.snapshot, steerableTurn) && (!queued.skill || skillCanSteer)");
    expect(card).toContain("steerQueuedPrompt(");
  });
});

describe("holding queues per session", () => {
  it("keeps sessions apart and forgets the empty ones", () => {
    const one = withQueue({}, "a", [entry("x")]);
    const two = withQueue(one, "b", [entry("y")]);
    expect(Object.keys(two).sort()).toEqual(["a", "b"]);

    const emptied = withQueue(two, "a", []);
    expect(Object.keys(emptied)).toEqual(["b"]);
    // The input is not mutated; React state depends on that.
    expect(Object.keys(two).sort()).toEqual(["a", "b"]);
  });
});
