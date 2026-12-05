import { describe, expect, it } from "vitest";

import type { SessionSnapshot } from "./generated/SessionSnapshot";
import type { StartTurnResponse } from "./generated/StartTurnResponse";
import appSource from "./App.tsx?raw";
import { canSteerTurn } from "./turnSteering";

const snapshot = (
  acceptsTurnSteering: boolean,
  agentId = "claude",
): SessionSnapshot =>
  ({ acceptsTurnSteering, agent: { id: agentId } } as unknown as SessionSnapshot);

const turn = { turnId: "t1" } as unknown as StartTurnResponse;

/**
 * The predicate and the action have to be one rule.
 *
 * An earlier change corrected `canSteer`, which decides whether the control is drawn, and
 * left `steerTurn` asking `session.agent.id !== "codex"` on its own. Claude
 * then got the Steer button and the Enter binding, and the function returned
 * silently: the user could type and nothing went anywhere, with no error to
 * explain it. A second copy of a rule is how that happens, so the guard is that
 * there is no second copy.
 */
describe("the composer's steering rule", () => {
  it("is never re-implemented against the Agent's name", () => {
    const steerBody = appSource.slice(
      appSource.indexOf("async function steerTurn()"),
      appSource.indexOf("async function applySessionConfigOption("),
    );
    expect(steerBody).not.toBe("");
    expect(steerBody).toContain("!canSteer");
    expect(steerBody).not.toMatch(/agent\.id\s*[!=]==?\s*["']/);
  });

  it("draws the control from the same predicate", () => {
    expect(appSource).toContain("const canSteer = canSteerTurn(");
  });
});

describe("steering the running turn", () => {
  /**
   * The regression this replaced: the composer asked whether the Agent was
   * Codex. Claude's preferred ACP transport answers `_session/steering` and
   * advertises it at initialize, so the name test hid a capability the process
   * had. Any Agent that advertises it must be offered it.
   */
  it("follows what the process advertised, not which Agent it is", () => {
    expect(canSteerTurn(snapshot(true, "claude"), turn)).toBe(true);
    expect(canSteerTurn(snapshot(true, "codex"), turn)).toBe(true);
    expect(canSteerTurn(snapshot(true, "muse"), turn)).toBe(true);
  });

  /**
   * Grok and Antigravity speak ACP without the steering extension, and every
   * native transport speaks no steering method at all. `agentd` refuses those,
   * so offering the control would only produce a late error in the composer.
   */
  it("stays hidden for a process that did not advertise it", () => {
    expect(canSteerTurn(snapshot(false, "codex"), turn)).toBe(false);
    expect(canSteerTurn(snapshot(false, "grok"), turn)).toBe(false);
    expect(canSteerTurn({} as unknown as SessionSnapshot, turn)).toBe(false);
  });

  /** Nothing to steer while the session is idle; that is a normal prompt. */
  it("needs a turn in flight", () => {
    expect(canSteerTurn(snapshot(true), undefined)).toBe(false);
    expect(canSteerTurn(undefined, turn)).toBe(false);
    expect(canSteerTurn(undefined, undefined)).toBe(false);
  });
});
