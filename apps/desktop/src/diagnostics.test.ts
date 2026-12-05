import { describe, expect, it } from "vitest";

import { appendDiagnosticLine, diagnosticReport, redactDiagnosticLine } from "./diagnostics";

describe("redactDiagnosticLine", () => {
  it("removes credentials, identity, native IDs, and user path segments", () => {
    const line = "email=ada@example.com Authorization: Bearer top-secret token=abc123 /home/person/x /mnt/c/Users/Ada Lovelace/.codex C:\\Users\\Ada Lovelace\\.codex id=8e3cab9b-4100-46de-83c9-909a4e885bad";
    const redacted = redactDiagnosticLine(line);
    expect(redacted).not.toContain("ada@example.com");
    expect(redacted).not.toContain("top-secret");
    expect(redacted).not.toContain("abc123");
    // No part of a user name with a space in it: the rule had stopped at the space.
    expect(redacted).not.toContain("Lovelace");
    expect(redacted).not.toContain("8e3cab9b");
    expect(redacted).toContain("/home/[user]/x");
    expect(redacted).toContain("/mnt/c/Users/[user]/.codex");
    expect(redacted).toContain("C:\\Users\\[user]\\.codex");
  });

  it("removes the user folder however a Windows path writes its slashes, and WSL's home from Windows", () => {
    const line = "npm ERR! at C:/Users/Ada Lovelace/AppData/npm file:///C:/Users/Ada%20Lovelace/x \\\\wsl.localhost\\Ubuntu\\home\\ada\\projects";
    const redacted = redactDiagnosticLine(line);
    expect(redacted).not.toContain("Lovelace");
    expect(redacted).not.toContain("\\ada\\");
    expect(redacted).toContain("C:/Users/[user]/AppData/npm");
    expect(redacted).toContain("file:///C:/Users/[user]/x");
    expect(redacted).toContain("\\home\\[user]\\projects");
  });

  it("redacts an address without backtracking on text that has none", () => {
    /**
     * The local-part matcher was unbounded, so on a long run of
     * address-legal characters containing no `@` -- a base64 blob, a stack
     * frame, a long path -- it backtracked at O(n^2). Measured, one
     * 4000-character line cost 7.2ms against 0.63ms bounded, and the buffer
     * keeps 200 lines. It showed up as this suite timing out roughly one run
     * in four, which is a real UI freeze wearing a flaky test as a disguise.
     *
     * The budget is deliberately loose -- this asserts the growth is not
     * quadratic, not that any particular machine is fast.
     */
    const started = performance.now();
    let lines: string[] = [];
    for (let index = 0; index < 230; index += 1) lines = appendDiagnosticLine(lines, `${index}:${"x".repeat(5000)}`);
    expect(performance.now() - started).toBeLessThan(1_500);

    // Still redacts, which is the half that matters.
    expect(redactDiagnosticLine("mail ada.lovelace@example.com now")).toContain("[redacted-email]");
    expect(redactDiagnosticLine("a@b.co")).toContain("[redacted-email]");
    expect(redactDiagnosticLine("first.last+tag@sub.domain.example.org")).not.toContain("first.last");
  });

  it("bounds retained lines and each line", () => {
    let lines: string[] = [];
    for (let index = 0; index < 230; index += 1) lines = appendDiagnosticLine(lines, `${index}:${"x".repeat(5000)}`);
    expect(lines).toHaveLength(200);
    expect(lines[0]).toMatch(/^30:/);
    expect(lines.at(-1)?.length).toBeLessThan(4120);
  });
});

describe("diagnosticReport", () => {
  it("contains only redacted discovery and whitelisted health summaries", () => {
    const report = diagnosticReport({
      generatedAt: "2026-08-24T00:00:00.000Z",
      connection: "connected",
      protocolVersion: 1,
      agents: [{ id: "codex", name: "Codex", available: true, version: "0.149.0", path: "/mnt/c/Users/Ada Lovelace/.codex/bin/codex", capabilities: [], models: [], reasoningEfforts: [] }],
      health: [{ id: "codex", available: true, auth: "signed_in", authMethod: "ChatGPT", subscription: "Plus", quotas: [{ label: "Weekly", remainingPercent: 64 }], detail: "Signed in", actions: [] }],
      lines: ["token=very-secret user@example.com"],
    });
    expect(report).toContain("Codex: available");
    expect(report).toContain("Weekly=64%");
    expect(report).not.toContain("Lovelace");
    expect(report).not.toContain("very-secret");
    expect(report).not.toContain("user@example.com");
    expect(report).toContain("review before sharing");
  });
});
