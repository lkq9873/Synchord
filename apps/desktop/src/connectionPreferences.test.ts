// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { autoConnectPaused, connectionEstablished, MIGRATION_RECONNECT_PAUSED } from "./connectionPreferences";

beforeEach(() => localStorage.clear());

describe("startup connection preference", () => {
  it("does not pause cold-start connection for a fresh profile", () => {
    expect(autoConnectPaused()).toBe(false);
  });

  it("pauses cold-start connection after an import until the next successful connect", () => {
    localStorage.setItem(MIGRATION_RECONNECT_PAUSED, "true");
    expect(autoConnectPaused()).toBe(true);
    connectionEstablished();
    expect(autoConnectPaused()).toBe(false);
  });

  it("ignores a malformed pause flag rather than pausing on corrupt data", () => {
    localStorage.setItem(MIGRATION_RECONNECT_PAUSED, "yes");
    expect(autoConnectPaused()).toBe(false);
  });

  it("attempts the opening connection when storage cannot be read", () => {
    const blocked = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("blocked"); });
    try {
      expect(autoConnectPaused()).toBe(false);
    } finally {
      blocked.mockRestore();
    }
  });

  it("clears the retired remembered host a connection used to leave behind", () => {
    localStorage.setItem("synchord.last-connected-host.v1", JSON.stringify({ distro: "Ubuntu", agentdPath: "agentd" }));
    connectionEstablished();
    expect(localStorage.getItem("synchord.last-connected-host.v1")).toBeNull();
  });
});
