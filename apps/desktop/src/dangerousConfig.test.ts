import { describe, expect, it } from "vitest";

import { agentsWithDangerousModes, dangerousConfigKey, dangerousModeValues, requiresDangerousConfigConfirmation } from "./dangerousConfig";
import { modeTone } from "./ComposerConfigPicker";

describe("modes that switch off the approval boundary", () => {
  /**
   * Observed mode catalogues. Each Agent advertises a mode
   * that removes the boundary — for a while only Claude's was recognised, so
   * Codex's and Antigravity's were selectable with no confirmation, no
   * persistent warning and no danger colour.
   */
  it.each([
    ["claude", "bypassPermissions"],
    ["codex", "agent-full-access"],
    ["codex", "cli-full-access"],
    ["codex", "cli-always-approve"],
    ["antigravity", "yolo"],
    ["antigravity", "full-access"],
    ["grok", "always-approve"],
    ["grok", "always-approve-sandboxed"],
    ["muse", "allowAll"],
    // Synchord's `muse --yolo` and `agy --dangerously-skip-permissions`
    // without the sandbox, the new conversations' default since 2026-09-24.
    ["muse", "full-access"],
  ])("requires confirmation for %s / %s", (agent, mode) => {
    expect(requiresDangerousConfigConfirmation(agent as never, "permission_mode", mode)).toBe(true);
    expect(requiresDangerousConfigConfirmation(agent as never, "mode", mode)).toBe(true);
    // Codex advertises collaboration_mode alongside mode; a dangerous value has
    // to be caught whichever id the adapter emits, because reading only
    // permission_mode left two Agents with no persistent warning at all.
    expect(requiresDangerousConfigConfirmation(agent as never, "collaboration_mode", mode)).toBe(true);
  });

  it.each([
    ["claude", "default"], ["claude", "plan"], ["claude", "acceptEdits"],
    ["codex", "read-only"], ["codex", "agent"], ["codex", "cli-policy"],
    ["antigravity", "default"], ["antigravity", "auto_edit"],
    ["grok", "yolo"], ["muse", "agent-full-access"],
    ["muse", "promptUnmatched"], ["muse", "onRequest"], ["muse", "denyUnmatched"],
  ])("leaves %s / %s alone", (agent, mode) => {
    expect(requiresDangerousConfigConfirmation(agent as never, "permission_mode", mode)).toBe(false);
  });

  it("does not fire on an unrelated setting that happens to share a value", () => {
    expect(requiresDangerousConfigConfirmation("codex", "model", "agent-full-access")).toBe(false);
    expect(requiresDangerousConfigConfirmation(undefined, "permission_mode", "yolo")).toBe(false);
  });

  it("treats dontAsk as unaudited rather than assuming it is safe or dangerous", () => {
    // It reads as though it belongs, but no audit says what it permits, and a
    // guessed policy is the mistake this project avoids elsewhere. Change this
    // when an audit lands, not before.
    expect(requiresDangerousConfigConfirmation("claude", "permission_mode", "dontAsk")).toBe(false);
  });

  it("names every Agent whose boundary can be switched off from here", () => {
    // Pinned rather than derived, so adding an Agent here is a deliberate edit
    // with a reason rather than something that arrives with a config option.
    // Muse Code joined: `muse exec --yolo` is the Agent's own single
    // flag for "disable approval and sandbox and trust this workspace"; MSP's
    // `allowAll` is the same boundary on the route that replaced exec.
    // Grok Build joined: `grok agent --always-approve` is a launch flag
    // rather than the unavailable `/always-approve` command an earlier decision rejected.
    expect(agentsWithDangerousModes().sort()).toEqual(["antigravity", "claude", "codex", "grok", "muse"]);
  });

  /**
   * Two lists that must agree: the one the safety layer acts on, and the one
   * the composer colours by. They agreed only by accident until this was
   * written. `modeTone` matches substrings -- `bypass`, `yolo`, `full-access` --
   * and `always-approve` matched none of them, so a mode that auto-approves
   * everything would have rendered as an ordinary neutral choice beside
   * `default`, with no red and no signal at all.
   */
  it("shows every dangerous mode as dangerous, not just treats it as one", () => {
    for (const value of dangerousModeValues()) {
      expect(modeTone(value), `${value} switches the boundary off but does not look like it`).toBe("danger");
    }
    expect(modeTone("always-approve")).toBe("danger");
  });

  it("recognises Muse Code's yolo whichever mode id it arrives under", () => {
    // Muse advertises `permission_mode`; the other ids are accepted because a
    // future adapter emitting `mode` must not slip past the same boundary.
    for (const configId of ["permission_mode", "mode", "collaboration_mode"]) {
      expect(requiresDangerousConfigConfirmation("muse", configId, "yolo")).toBe(true);
    }
    // The default is not dangerous, and neither is an unrelated option that
    // happens to carry the same value.
    expect(requiresDangerousConfigConfirmation("muse", "permission_mode", "default")).toBe(false);
    expect(requiresDangerousConfigConfirmation("muse", "model", "yolo")).toBe(false);
    // Grok's is `always-approve`, not `yolo`. The lists are per-Agent because a
    // value one Agent treats as dangerous can be meaningless to another.
    expect(requiresDangerousConfigConfirmation("grok", "permission_mode", "yolo")).toBe(false);
    expect(requiresDangerousConfigConfirmation("muse", "permission_mode", "always-approve")).toBe(false);
  });
});

describe("a dismissed Bypass warning cannot outlive the mode it described", () => {
  /**
   * An earlier change let the composer's Bypass notice be acknowledged, because three lines
   * of red under the composer for a whole session was reported as exactly
   * that. The acknowledgement is keyed to `dangerousConfigKey`, so the thing
   * that has to be true is that the key moves whenever the answer moves --
   * otherwise a dismissal taken for one boundary would silence a different one
   * switched on later, which is the only way this feature could be worse than
   * not having it.
   */
  const option = (id: string, currentValue: string) => ({ id, currentValue });

  it("is empty while no dangerous mode is set", () => {
    expect(dangerousConfigKey("claude", [option("permission_mode", "acceptEdits")])).toBe("");
    expect(dangerousConfigKey("codex", [option("mode", "read-only")])).toBe("");
    expect(dangerousConfigKey(undefined, [option("mode", "yolo")])).toBe("");
  });

  it("is non-empty exactly when the one-option check says so", () => {
    for (const [agent, id, value] of [
      ["claude", "permission_mode", "bypassPermissions"],
      ["codex", "mode", "agent-full-access"],
      ["antigravity", "mode", "yolo"],
    ] as const) {
      expect(dangerousConfigKey(agent, [option(id, value)]).length > 0)
        .toBe(requiresDangerousConfigConfirmation(agent, id, value));
    }
  });

  it("changes when the mode is switched off, so the notice comes back if it returns", () => {
    const on = dangerousConfigKey("antigravity", [option("mode", "yolo")]);
    const off = dangerousConfigKey("antigravity", [option("mode", "default")]);
    expect(on).not.toBe(off);
    expect(dangerousConfigKey("antigravity", [option("mode", "yolo")])).toBe(on);
  });

  it("changes when a different dangerous mode replaces the acknowledged one", () => {
    // The case an id-only or a boolean key would miss: still dangerous, still
    // the same option, but not the boundary the user agreed to.
    const codex = dangerousConfigKey("codex", [option("collaboration_mode", "agent-full-access")]);
    expect(codex).not.toBe(dangerousConfigKey("codex", [option("mode", "agent-full-access")]));
    expect(dangerousConfigKey("claude", [option("permission_mode", "bypassPermissions")]))
      .not.toBe(dangerousConfigKey("antigravity", [option("mode", "yolo")]));
  });

  it("ignores the options that are not a mode at all", () => {
    expect(dangerousConfigKey("antigravity", [option("model", "yolo"), option("mode", "yolo")]))
      .toBe("mode=yolo");
  });
});
