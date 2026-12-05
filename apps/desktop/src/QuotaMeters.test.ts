import { describe, expect, it } from "vitest";

import { resetMoment } from "./QuotaMeters";

describe("when a window resets", () => {
  // 2026-10-14 10:50 in the machine's own zone.
  const now = new Date(2026, 9, 14, 10, 50).getTime();
  it("says today and tomorrow by the time, later days by the date", () => {
    expect(resetMoment(new Date(2026, 9, 14, 15, 33).getTime(), now, "zh-Hans")).toBe("今天 15:33");
    expect(resetMoment(new Date(2026, 9, 15, 0, 59).getTime(), now, "zh-Hans")).toBe("明天 00:59");
    expect(resetMoment(new Date(2026, 9, 21, 10, 33).getTime(), now, "zh-Hans")).toBe("10月21日");
    expect(resetMoment(new Date(2026, 9, 14, 15, 33).getTime(), now, "en")).toBe("today 15:33");
    expect(resetMoment(new Date(2026, 9, 21, 10, 33).getTime(), now, "en")).toBe("Oct 21");
    expect(resetMoment(new Date(2026, 9, 15, 0, 59).getTime(), now, "ja")).toBe("明日 00:59");
  });
});
