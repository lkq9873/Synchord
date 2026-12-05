import { describe, expect, it } from "vitest";

import { contextTone, formatTokens, latestContextUsage } from "./contextUsage";
import type { SessionEvent } from "./generated/SessionEvent";

const usage = (used: number, size: number): SessionEvent => ({
  sessionId: "s" as never, seq: 1, turnId: undefined,
  event: { type: "context_usage", used, size },
} as unknown as SessionEvent);

const other: SessionEvent = ({
  sessionId: "s", seq: 2, event: { type: "agent_message_chunk", text: "hi" },
} as unknown as SessionEvent);

describe("the context reading", () => {
  /**
   * Absence is the common case and has to stay expressible: Antigravity reports
   * per-step tokens with no window and Muse reports neither, so two of the five
   * Agents can never fill this in. A control that always rendered would show
   * them a ring against a number nobody has.
   */
  it("is nothing when nothing reported one", () => {
    expect(latestContextUsage(undefined, [])).toBeUndefined();
    expect(latestContextUsage(null, [other])).toBeUndefined();
  });

  it("refuses a window of zero rather than dividing by it", () => {
    expect(latestContextUsage({ used: 10, size: 0 }, [])).toBeUndefined();
    expect(latestContextUsage(undefined, [usage(10, 0)])).toBeUndefined();
  });

  it("starts from the snapshot, so a reopened session is not blank until its next turn", () => {
    expect(latestContextUsage({ used: 50_000, size: 200_000 }, [])).toEqual({
      used: 50_000, size: 200_000, fraction: 0.25,
    });
  });

  it("lets a newer event override the snapshot, and the last event win", () => {
    const reading = latestContextUsage({ used: 10, size: 200_000 }, [usage(50_000, 200_000), other, usage(90_000, 200_000)]);
    expect(reading).toEqual({ used: 90_000, size: 200_000, fraction: 0.45 });
  });

  it("clamps a turn that overran its own window", () => {
    // Agents report what they report. 130% is not drawable and not worth
    // refusing either -- the number stays exact in the label.
    expect(latestContextUsage(undefined, [usage(260_000, 200_000)])?.fraction).toBe(1);
  });
});

describe("reading it at a glance", () => {
  it("keeps small counts exact and shortens the rest", () => {
    expect(formatTokens(0)).toBe("0");
    expect(formatTokens(999)).toBe("999");
    expect(formatTokens(1_000)).toBe("1k");
    expect(formatTokens(53_000)).toBe("53k");
    expect(formatTokens(1_500)).toBe("1.5k");
    expect(formatTokens(272_000)).toBe("272k");
    expect(formatTokens(1_200_000)).toBe("1.2M");
  });

  it("changes colour only near the top", () => {
    // Only the colour depends on these; the number is always exact, so a
    // threshold being wrong misleads nobody about the reading itself.
    expect(contextTone(0)).toBe("neutral");
    expect(contextTone(0.74)).toBe("neutral");
    expect(contextTone(0.75)).toBe("warning");
    expect(contextTone(0.89)).toBe("warning");
    expect(contextTone(0.9)).toBe("danger");
    expect(contextTone(1)).toBe("danger");
  });
});
