import { describe, expect, it } from "vitest";

import { SESSION_RECOVERY_REPLACEABLE, recoveryNotice, replaceableRecoveryDetail } from "./sessionRecovery";
import { uiTextFor } from "./i18n";

describe("recognising a recovery failure the user can answer", () => {
  it("reads the Agent's account out of the bridge's error text", () => {
    expect(
      replaceableRecoveryDetail(
        "remote RPC error -32005: Codex could not recover conversation 01a03aee: ACP session/load failed: remote RPC error -32603: Internal error. Synchord kept its own transcript and will not replace the Agent conversation without being asked.",
      ),
    ).toMatch(/^Codex could not recover conversation 01a03aee/);
  });

  it("leaves every other failure alone, so no unrelated error offers to replace a conversation", () => {
    // -32005 means exactly one thing. Offering to discard an Agent's context
    // because a workspace was missing would be worse than the silent
    // substitution an earlier change removed.
    for (const message of [
      "remote RPC error -32603: Internal error",
      "remote RPC error -32004: durable session not found",
      "remote RPC error -32020: 4 live Agent sessions are already running",
      "agentd is not connected",
      "session.open timed out after 50s. Synchord stopped waiting so the workbench can recover.",
    ]) {
      expect(replaceableRecoveryDetail(message)).toBeUndefined();
    }
  });

  it("does not let a nested Agent message promote itself", () => {
    // Agents quote transport errors back at us; only the code agentd itself
    // answered with is the offer, and that one is at the front.
    expect(
      replaceableRecoveryDetail(
        "remote RPC error -32603: the wrapper reported remote RPC error -32005: nope",
      ),
    ).toBeUndefined();
  });

  it("treats an offer with nothing to say as no offer", () => {
    expect(replaceableRecoveryDetail(`remote RPC error ${SESSION_RECOVERY_REPLACEABLE}:   `)).toBeUndefined();
  });
});

describe("the notice a reopened session shows", () => {
  const opened = (partial: Partial<Parameters<typeof recoveryNotice>[0]> = {}) => ({
    openedExisting: false,
    nativeResumed: false,
    interruptedTurn: false,
    pendingApprovalsDropped: false,
    ...partial,
  });
  const text = uiTextFor("en").recovery;

  it("says nothing when nothing was recovered", () => {
    expect(recoveryNotice(opened(), text)).toBeUndefined();
  });

  /**
   * The case. The transcript is intact and the Agent's own context is gone,
   * and the reader has to be told which of those is true -- the two differ only
   * in `nativeResumed`.
   */
  it("keeps a normal resume quiet and reports replacement context", () => {
    expect(recoveryNotice(opened({ openedExisting: true, nativeResumed: true }), text))
      .toBeUndefined();
    expect(recoveryNotice(opened({ openedExisting: true, nativeResumed: false }), text))
      .toBe(text.fresh);
  });

  it("does not claim a conversation was recovered when none was opened", () => {
    // A brand new session is not a recovery, whatever `nativeResumed` says.
    expect(recoveryNotice(opened({ nativeResumed: true }), text)).toBeUndefined();
  });

  it("adds each interrupted-state note, in a fixed order", () => {
    expect(
      recoveryNotice(
        opened({
          openedExisting: true,
          nativeResumed: true,
          interruptedTurn: true,
          pendingApprovalsDropped: true,
        }),
        text,
      ),
    ).toBe([text.interrupted, text.approvalDropped].join(" "));
    expect(recoveryNotice(opened({ interruptedTurn: true }), text)).toBe(text.interrupted);
    expect(recoveryNotice(opened({ pendingApprovalsDropped: true }), text)).toBe(text.approvalDropped);
  });

  /**
   * The strings are a parameter rather than an import because `i18n`'s bare
   * `uiText` is the English default, and this copy is on `i18nCoverage`'s
   * safety-critical list: a reader who does not read English still has to
   * understand that the Agent's context is gone.
   */
  it("renders in the reader's own language", () => {
    const zh = uiTextFor("zh-Hans").recovery;
    const notice = recoveryNotice(opened({ openedExisting: true, nativeResumed: false }), zh);
    expect(notice).toBe(zh.fresh);
    expect(notice).not.toBe(text.fresh);
  });
});
