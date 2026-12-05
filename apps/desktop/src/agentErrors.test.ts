import { describe, expect, it } from "vitest";

import { classifyAgentError } from "./agentErrors";
import { uiTextFor } from "./i18n";

const antigravityAccount = Object.values(import.meta.glob("../../../crates/agentd/src/antigravity_server/account.rs", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>)[0] ?? "";

describe("classifyAgentError", () => {
  it("reads Claude Code's own limits as a quota reached", () => {
    // Claude Code 2.1.306's words; the first ended a turn on 2026-10-24 and
    // read as an unknown failure.
    for (const words of [
      "You've hit your session limit · resets 11:10am (Asia/Tokyo)",
      "You've hit your weekly limit · resets Oct 28, 9am (Asia/Tokyo)",
      "You've hit your monthly spend limit · your monthly limit resets Nov 1",
      "You've reached your Fable limit.",
      "You\u2019ve hit your limit",
    ]) expect(classifyAgentError(words)).toMatchObject({ kind: "quota", issue: "quotaReached", retryable: false });
    // A limit that is not the person's allowance stays what it was.
    expect(classifyAgentError("File content exceeds the maximum allowed size limit").issue).not.toBe("quotaReached");
  });

  // Muse Code 1.4.24 on Windows, Full access in a WSL folder.
  it("names Muse Code's refusal to trust a WSL folder, and only a WSL one", () => {
    const at = (path: string) => `failed to create agent session: remote RPC error -32603: internal error: compose session runtime: resolve serve project trust: failed to resolve project root for trust at ${path}: workspace trust target is unavailable or changed`;
    expect(classifyAgentError(at("\\\\wsl.localhost\\Ubuntu\\home\\person\\projects\\demo"))).toEqual({ kind: "workspace", issue: "museWslTrust", retryable: false });
    expect(classifyAgentError(at("\\\\wsl$\\Ubuntu\\home\\person\\ws")).issue).toBe("museWslTrust");
    // Another share is not measured, so not said to be WSL.
    expect(classifyAgentError(at("\\\\fileserver\\team\\repo")).issue).not.toBe("museWslTrust");
    for (const locale of ["en", "zh-Hans", "ja"] as const) {
      const copy = uiTextFor(locale).agentErrors.museWslTrust;
      expect(copy.title).toMatch(/Muse Code/);
      expect(copy.action).toMatch(/AGENTS\.md/);
    }
  });

  it("keeps auth, quota, policy, and transient state actions distinct", () => {
    expect(classifyAgentError("authentication required").kind).toBe("authentication");
    expect(classifyAgentError("HTTP 429 rate limit reached").kind).toBe("quota");
    expect(classifyAgentError("permission denied by policy").kind).toBe("permission");
    expect(classifyAgentError("failed to initialize sqlite state runtime")).toMatchObject({ kind: "native_state", retryable: true });
    expect(classifyAgentError("remote RPC error -32603: failed to create agent session: Codex state is temporarily unavailable while Codex Desktop may be updating or switching accounts.")).toMatchObject({
      kind: "native_state",
      issue: "codexStateUpdating",
      retryable: true,
    });
    expect(classifyAgentError("another live Agent turn is already running in this workspace")).toMatchObject({ kind: "conflict", retryable: false });
    // Retired on 2026-09-24, like the Codex and Claude Code ACP routes.
    expect(classifyAgentError("Official Antigravity ACP is not installed. Configure SYNCHORD_ANTIGRAVITY_ACP_PATH.")).toMatchObject({
      kind: "process",
      issue: "transportRetired",
      retryable: false,
    });
    expect(classifyAgentError("Official Codex ACP wrapper is not installed. Configure SYNCHORD_CODEX_ACP_PATH.")).toMatchObject({
      kind: "process",
      issue: "transportRetired",
      retryable: false,
    });
    expect(classifyAgentError("Official Claude Code ACP wrapper is not installed. Configure SYNCHORD_CLAUDE_ACP_PATH.")).toMatchObject({
      kind: "process",
      issue: "transportRetired",
      retryable: false,
    });
  });

  it("names a model out of capacity, as Antigravity reports it after a reply", () => {
    const reported = "API error (attempt 1): UNAVAILABLE (code 503): No capacity available for model gemini-3.8-flash-high on the server";
    expect(classifyAgentError(reported)).toMatchObject({ kind: "model", issue: "modelCapacity", retryable: true });
    // A durable-state capacity boundary is not a model's capacity.
    expect(classifyAgentError("durable state exceeds a capacity boundary: serialized index is 9 bytes").issue).not.toBe("modelCapacity");
    expect(uiTextFor("zh-Hans").agentErrors.modelCapacity.title).toBe("模型暂时没有容量");
  });

  it("sends a signed-out Antigravity to its own sign-in, not to its CLI's", () => {
    // The sentence agentd answers with, read from its source: a reworded Rust
    // string must not fall back to advice that names the CLI.
    const sentence = /NOT_SIGNED_IN: &str =\s*"([^"]+)"/.exec(antigravityAccount)?.[1];
    expect(sentence).toBeTruthy();
    const classified = classifyAgentError(`remote RPC error -32603: failed to create agent session: ${sentence}`);
    expect(classified).toEqual({ kind: "authentication", issue: "antigravitySignInRequired", retryable: false });
    // Every other Agent keeps the general advice.
    expect(classifyAgentError("Codex is not signed in").issue).toBe("signInRequired");
    // Claude Code's words when its sign-in lapsed (2.1.306).
    expect(classifyAgentError("Failed to authenticate: OAuth session expired and could not be refreshed").issue).toBe("signInRequired");
    expect(classifyAgentError("Invalid API key · Please run /login").issue).toBe("signInRequired");
    for (const locale of ["en", "zh-Hans", "ja"] as const) {
      const copy = uiTextFor(locale);
      const { title, action } = copy.agentErrors.antigravitySignInRequired;
      expect(title).toContain("Antigravity");
      // It names the page the notice's button opens and the button on it.
      expect(action).toContain(copy.agentStatus.usage.title);
      expect(action).toContain(copy.account.signIn);
    }
  });

  it("does not invent a category for an unknown vendor message", () => {
    expect(classifyAgentError("provider emitted mystery code F42")).toMatchObject({ kind: "unknown", retryable: false });
  });
});

describe("session recovery failure", () => {
  it("explains a conversation the Agent no longer has, rather than nesting transport errors", () => {
    // The messages agentd now emits, one per adapter family, so a reworded
    // Rust string cannot leave this classifier matching nothing.
    for (const message of [
      "Codex could not recover conversation 01a03aee: ACP session/load failed: remote RPC error -32603: Internal error. Synchord kept its own transcript and will not replace the Agent conversation without being asked.",
      "Claude Code ACP could not recover conversation e4b1647c: ACP session/load failed: remote RPC error -32002: Resource not found. Synchord kept its own transcript and will not replace the Agent conversation without being asked.",
      "Antigravity could not recover conversation 7f31: native resume failed: driver exited. Synchord kept its own transcript and will not replace the Agent conversation without being asked.",
    ]) {
      const classified = classifyAgentError(message);
      expect(classified.kind).toBe("native_state");
      expect(classified.issue).toBe("conversationGone");
      expect(classified.retryable).toBe(false);
    }
  });

  it("still tells the reader about the choice, in both locales", () => {
    // The copy names the choice. Leaving deletion as the only move is
    // exactly what the hard failure did wrong. The assertion moved here with
    // the words themselves -- the classifier returns a key now, so checking it
    // for prose would check nothing.
    expect(uiTextFor("en").agentErrors.conversationGone.action).toContain("Open the session again");
    for (const locale of ["en", "zh-Hans"] as const) {
      const action = uiTextFor(locale).agentErrors.conversationGone.action;
      expect(action.toLowerCase()).not.toContain("delete");
      expect(action).not.toContain("删除");
      expect(action.length).toBeGreaterThan(40);
    }
  });

  it("does not claim a recoverable native state, which would invite a pointless retry", () => {
    // An earlier decision keeps automatic retry for states proven transient; a conversation
    // the Agent has forgotten is not one of them.
    expect(classifyAgentError("could not recover conversation abc").retryable).toBe(false);
  });
});
