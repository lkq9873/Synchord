import { describe, expect, it, vi } from "vitest";

import dialogSource from "./AgentSettingsDialog.tsx?raw";

import {
  canInstallEmbedded,
  connectFailureMessage,
  connectOncePreviousServiceGone,
  distroOptionLabel,
  hostStatusIsError,
  hostStatusSummary,
  parseConnectFailure,
  type WslHostStatus,
} from "./wslHost";
import { serviceMessage } from "./serviceText";

const available: WslHostStatus = {
  hostKind: "wsl", presence: "available",
  distros: [{ name: "Ubuntu", state: "running", version: 2, default: true }],
  defaultDistro: "Ubuntu",
  selectedDistro: "Ubuntu",
  selectedDistroFound: true,
  agentd: { status: "found", path: "/home/user/.local/bin/agentd", version: "0.1.0", protocolVersion: 1 },
  embedded: { available: true, version: "0.1.0", matchesInstalled: true },
};

/**
 * A native host has no distribution, and the settings must not ask for one.
 *
 * The picker falls back to a free-text field when the distro list is empty,
 * which is right on Windows -- WSL may be installed with none registered yet --
 * and wrong on Linux, where the list is empty because the concept does not
 * exist. `hostKind` is what tells those two empties apart.
 */
describe("the Agent host kind", () => {
  it("is what the distro row is drawn from, not the list being empty", () => {
    const dialog = dialogSource;
    const row = dialog.slice(dialog.indexOf("connectionCopy.distro"), dialog.indexOf("connectionCopy.agentdPath"));
    expect(row).not.toBe("");
    // The whole row is behind the host kind, not behind the list length; on
    // a Windows desktop, behind where the Agents run.
    expect(dialog).toContain('(environment ? !onWindows : wslHost?.hostKind !== "native") && <label>{connectionCopy.distro}');
  });
});

describe("WSL host presentation", () => {
  it("parses closed connect-failure JSON from the desktop bridge", () => {
    const encoded = JSON.stringify({
      reason: "agentdMissing",
      message: "agentd was not found in this WSL distro. Check the path or install a matching agentd into ~/.local/bin.",
    });
    expect(parseConnectFailure(encoded).reason).toBe("agentdMissing");
    expect(connectFailureMessage(encoded)).toContain("agentd was not found");
    expect(parseConnectFailure("failed to start wsl.exe: os error 2").reason).toBe("spawnFailed");
    expect(parseConnectFailure("{not-json").reason).toBe("spawnFailed");
    expect(parseConnectFailure({ reason: "nope", message: "x" }).reason).toBe("spawnFailed");
  });

  it("labels distros and summarizes honest host states", () => {
    expect(distroOptionLabel(available.distros[0])).toBe("Ubuntu (running, default, WSL 2)");
    expect(hostStatusSummary(available)).toContain("agentd 0.1.0");
    expect(hostStatusSummary(available)).toContain("/home/user/.local/bin/agentd");
    expect(hostStatusSummary({ ...available, presence: "missingWsl", distros: [], selectedDistroFound: false, agentd: { status: "unprobed" } })).toContain("wsl.exe was not found");
    expect(hostStatusSummary({ ...available, selectedDistro: "Debian", selectedDistroFound: false, agentd: { status: "unprobed" } })).toContain("Debian");
    expect(hostStatusSummary({ ...available, agentd: { status: "missing" } })).toContain("agentd was not found");
    expect(canInstallEmbedded(available)).toBe(false);
    expect(canInstallEmbedded({ ...available, agentd: { status: "missing" }, embedded: { available: true, version: "0.1.0", matchesInstalled: false } })).toBe(true);
    expect(hostStatusSummary({ ...available, embedded: { available: true, version: "0.1.0", matchesInstalled: false } })).toContain("Desktop embeds 0.1.0");
  });

  // Reported 2026-11-19 (Antigravity's settings copy review): the Connection
  // page showed these in English in a Chinese window.
  it("is said in the reader's language, every state of it", () => {
    const states: WslHostStatus[] = [
      available,
      { ...available, agentd: { status: "found", path: "/opt/agentd" }, embedded: { available: true, version: "0.2.0", matchesInstalled: false } },
      { ...available, presence: "probeFailed", distros: [], selectedDistroFound: false, agentd: { status: "unprobed" } },
      { ...available, selectedDistro: "Debian", selectedDistroFound: false, agentd: { status: "unprobed" } },
      { ...available, agentd: { status: "missing" } }, { ...available, hostKind: "native", agentd: { status: "missing" } },
      { ...available, agentd: { status: "notExecutable" } }, { ...available, hostKind: "native", agentd: { status: "notExecutable" } },
      { ...available, agentd: { status: "timedOut" } }, { ...available, agentd: { status: "unexpectedOutput" } },
      { ...available, agentd: { status: "unprobed" } }, { ...available, hostKind: "native", agentd: { status: "unprobed" } },
    ];
    for (const state of states) {
      const english = hostStatusSummary(state);
      for (const locale of ["zh-Hans", "ja"] as const) expect(serviceMessage(locale, english), `${locale}: ${english}`).not.toBe(english);
    }
    expect(serviceMessage("zh-Hans", hostStatusSummary(available))).toBe("agentd 0.1.0 · 协议 1 · 位置 /home/user/.local/bin/agentd");
    expect(serviceMessage("zh-Hans", hostStatusSummary(states[1]))).toBe("agentd · 位置 /opt/agentd · 桌面版自带 0.2.0");
  });
});

describe("classifying a host status as a fault", () => {
  /**
   * The settings dialog and the rail's drawer each decided this for themselves,
   * and disagreed: the dialog treated `notExecutable` as an error, the drawer
   * did not, so an agentd that exists but cannot run showed red in one place
   * and neutral in the other. `notExecutable` is the case that pins the fix.
   */
  it.each(["missing", "notExecutable", "timedOut", "unexpectedOutput"] as const)(
    "reports agentd %s as a fault",
    (status) => {
      expect(hostStatusIsError({ ...available, agentd: { status } })).toBe(true);
    },
  );

  it("reports a working host and an unprobed one as no fault", () => {
    expect(hostStatusIsError(available)).toBe(false);
    // Not yet probed is not the same as broken; it is what the drawer shows
    // before Connect has been pressed.
    expect(hostStatusIsError({ ...available, agentd: { status: "unprobed" } })).toBe(false);
  });

  it("reports an absent WSL or a missing distro as a fault", () => {
    expect(hostStatusIsError({ ...available, presence: "missingWsl" })).toBe(true);
    expect(hostStatusIsError({ ...available, selectedDistro: "Debian", selectedDistroFound: false })).toBe(true);
  });
});

describe("a start that meets the previous window's service still closing", () => {
  // agentd refuses at start while the last one holds the state's lock (persistence.rs `InUse`).
  const busy = new Error(JSON.stringify({
    reason: "protocolMismatch",
    message: "agentd stopped before it answered.",
    detail: "Error: another Synchord service is already using /home/person/.local/state/synchord; close the other Synchord window or service and try again",
  }));

  it("tries again while that service holds the state, and connects once it has gone", async () => {
    const connect = vi.fn().mockRejectedValueOnce(busy).mockRejectedValueOnce(busy).mockResolvedValue("connected");
    const beforeRetry = vi.fn(async () => undefined);
    await expect(connectOncePreviousServiceGone(connect, beforeRetry, 0)).resolves.toBe("connected");
    expect(connect).toHaveBeenCalledTimes(3);
    expect(beforeRetry).toHaveBeenCalledTimes(2);
  });

  it("says so after its last try, and never tries again for another failure", async () => {
    const stuck = vi.fn().mockRejectedValue(busy);
    await expect(connectOncePreviousServiceGone(stuck, async () => undefined, 0, 3)).rejects.toBe(busy);
    expect(stuck).toHaveBeenCalledTimes(3);
    const missing = new Error(JSON.stringify({ reason: "agentdMissing", message: "agentd was not found in this WSL distro." }));
    const once = vi.fn().mockRejectedValue(missing);
    await expect(connectOncePreviousServiceGone(once, async () => undefined, 0)).rejects.toBe(missing);
    expect(once).toHaveBeenCalledTimes(1);
  });
});
