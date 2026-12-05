import { describe, expect, it } from "vitest";

import type { AgentDescriptor } from "./generated/AgentDescriptor";
import { describeAgentRescan } from "./agentRescan";

function agent(overrides: Partial<AgentDescriptor> & Pick<AgentDescriptor, "id" | "name">): AgentDescriptor {
  return {
    available: false,
    capabilities: [],
    models: [],
    path: overrides.id,
    reasoningEfforts: [],
    version: undefined,
    ...overrides,
  };
}

describe("describeAgentRescan", () => {
  it("reports install, removal, and version changes without exposing vendor types", () => {
    const previous = [
      agent({ id: "codex", name: "Codex", available: true, version: "1.0", path: "/codex" }),
      agent({ id: "claude", name: "Claude Code" }),
      agent({ id: "grok", name: "Grok Build", available: true, version: "1.0" }),
    ];
    const current = [
      agent({ id: "codex", name: "Codex", available: true, version: "1.1", path: "/codex" }),
      agent({ id: "claude", name: "Claude Code", available: true, version: "2.1", path: "/claude" }),
      agent({ id: "grok", name: "Grok Build" }),
    ];

    const summary = describeAgentRescan(previous, current);
    expect(summary).toContain("Codex changed from 1.0 to 1.1");
    expect(summary).toContain("Claude Code is now available");
    expect(summary).toContain("Grok Build is no longer available");
    expect(summary).toContain("2 Agents available");
  });

  it("reports a stable discovery snapshot", () => {
    const agents = [agent({ id: "muse", name: "Muse Code", available: true, version: "0.2" })];
    expect(describeAgentRescan(agents, agents)).toBe(
      "No installation, path, or version changes detected. 1 Agent available.",
    );
  });
});
