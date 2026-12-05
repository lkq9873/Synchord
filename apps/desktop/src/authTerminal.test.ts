import { describe, expect, it } from "vitest";

import { signInFinished } from "./authTerminal";

describe("a sign-in window that has done its work", () => {
  const signIn = { action: "sign_in", exited: true, signedInBefore: false };

  it("closes once its program has ended and the account reads as signed in", () => {
    expect(signInFinished(signIn, false, "signed_in")).toBe(true);
  });

  it("waits for the program to end and for the account to be read again", () => {
    expect(signInFinished({ ...signIn, exited: false }, false, "signed_in")).toBe(false);
    expect(signInFinished(signIn, true, "signed_in")).toBe(false);
  });

  it("stays open when the sign-in is not known to have worked", () => {
    expect(signInFinished(signIn, false, "signed_out")).toBe(false);
    expect(signInFinished(signIn, false, "unknown")).toBe(false);
    expect(signInFinished(signIn, false, undefined)).toBe(false);
  });

  // Codex's 2026-10-12 slice: Antigravity's own sign-in program ends with 0
  // only when the sign-in went through, a change of account included.
  it("closes after a change of account its program says went through", () => {
    const change = { ...signIn, agent: "antigravity" as const, signedInBefore: true, exitCode: 0 };
    expect(signInFinished(change, false, "signed_in")).toBe(true);
    expect(signInFinished({ ...change, exitCode: 1 }, false, "signed_in")).toBe(false);
    expect(signInFinished(change, true, "signed_in")).toBe(false);
    expect(signInFinished({ ...change, agent: "codex" }, false, "signed_in")).toBe(false);
  });

  it("stays open for a change of account, a sign-out and an account page", () => {
    // Signed in before and after: nothing says the change went through.
    expect(signInFinished({ ...signIn, signedInBefore: true }, false, "signed_in")).toBe(false);
    expect(signInFinished({ ...signIn, signedInBefore: true, exitCode: 0 }, false, "signed_in")).toBe(false);
    expect(signInFinished({ ...signIn, action: "sign_out" }, false, "signed_in")).toBe(false);
    expect(signInFinished({ ...signIn, action: "inspect_account" }, false, "signed_in")).toBe(false);
  });
});
