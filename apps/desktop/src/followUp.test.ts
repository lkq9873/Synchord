import { describe, expect, it } from "vitest";

import { followUpSubmit, readFollowUp, writeFollowUp } from "./followUp";

function memory() {
  const values = new Map<string, string>();
  return { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); } };
}

describe("a message sent while the Agent works (G02)", () => {
  it("queues by default and steers only where steering was chosen", () => {
    const store = memory();
    expect(readFollowUp(store)).toBe("queue");
    expect(followUpSubmit("steer", "queue")).toBe("queue");
    writeFollowUp("steer", store);
    expect(readFollowUp(store)).toBe("steer");
    expect(followUpSubmit("steer", "steer")).toBe("steer");
    // What could not steer anyway, and a plain send, are left as they are.
    expect(followUpSubmit("queue", "steer")).toBe("queue");
    expect(followUpSubmit("send", "queue")).toBe("send");
  });

  it("reads anything else as the default", () => {
    const store = memory();
    store.setItem("synchord.desktop.followUp.v1", "sideways");
    expect(readFollowUp(store)).toBe("queue");
    expect(readFollowUp({ getItem: () => { throw new Error("denied"); }, setItem: () => undefined })).toBe("queue");
  });
});
