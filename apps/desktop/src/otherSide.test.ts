import { describe, expect, it } from "vitest";

import type { AgentDescriptor } from "./generated/AgentDescriptor";
import { behindOther, cardSide, signedOutSomewhere } from "./otherSide";

const agent = (id: string, version?: string) => ({ id, name: id, available: true, version, capabilities: [], models: [], reasoningEfforts: [] }) as unknown as AgentDescriptor;

/**
 * The dot on the other side's tab reads each side's discovery as the
 * Agents report it (both sides of the person's desktop).
 */
describe("an Agent behind the same Agent on the other side", () => {
  it("compares the versions the Agents report, whatever words surround them", () => {
    expect(behindOther([agent("claude", "2.1.322 (Claude Code)")], [agent("claude", "2.1.325 (Claude Code)")])).toBe(true);
    expect(behindOther([agent("claude", "2.1.325 (Claude Code)")], [agent("claude", "2.1.322 (Claude Code)")])).toBe(false);
    expect(behindOther([agent("codex", "codex-cli 0.164.0")], [agent("codex", "codex-cli 0.169.0")])).toBe(true);
    expect(behindOther([agent("grok", "grok 1.0.77 (50ca579fa996) [stable]")], [agent("grok", "grok 1.0.70 (0c1f5e2a) [stable]")])).toBe(false);
    expect(behindOther([agent("muse", "Muse Code 1.4.13 (1.4.13-R8500.2)")], [agent("muse", "Muse Code 1.4.20 (1.4.20-R8619.1)")])).toBe(true);
    // Numerically, not as text: 2.32.1 is after 2.4.0.
    expect(behindOther([agent("antigravity", "2.4.0")], [agent("antigravity", "2.32.1")])).toBe(true);
  });

  it("says nothing where either side reports no version, or the Agent is only on one side", () => {
    expect(behindOther([agent("claude", "2.1.322 (Claude Code)")], [agent("claude")])).toBe(false);
    expect(behindOther([agent("claude")], [agent("claude", "2.1.325")])).toBe(false);
    expect(behindOther([agent("claude", "2.1.322")], [agent("codex", "9.9.9")])).toBe(false);
    expect(behindOther([agent("claude", "2.1.322")], [agent("claude", "2.1.322")])).toBe(false);
  });
});

it("finds an account signed out among a side's readings", () => {
  expect(signedOutSomewhere([{ auth: "signed_in" }, { auth: "unknown" }] as never)).toBe(false);
  expect(signedOutSomewhere([{ auth: "signed_in" }, { auth: "signed_out" }] as never)).toBe(true);
});

describe("a card a service sent by itself", () => {
  const service = (side: "wsl" | "windows", serviceId: string, primary: boolean) => ({ side, serviceId, primary, state: "connected" }) as never;
  it("goes with the side that sent it, and nowhere for a service no longer shown", () => {
    expect(cardSide({ dual: false, services: [] }, "any")).toBe("front");
    expect(cardSide(undefined, "any")).toBe("front");
    const both = { dual: true, services: [service("wsl", "wsl-1", true), service("windows", "win-1", false)] };
    expect(cardSide(both, "wsl-1")).toBe("front");
    expect(cardSide(both, "win-1")).toBe("other");
    expect(cardSide(both, "gone")).toBeUndefined();
  });
});
