import { describe, expect, it } from "vitest";

import { setupStep, wslUsable } from "./setupSteps";
import type { WslDistro, WslHostStatus } from "./wslHost";

const distro = (name: string, isDefault = false): WslDistro => ({ name, state: "stopped", version: 2, default: isDefault });
const host = (over: Partial<WslHostStatus>): WslHostStatus => ({
  hostKind: "wsl", presence: "available", distros: [distro("Ubuntu", true)], defaultDistro: "Ubuntu", selectedDistro: "Ubuntu", selectedDistroFound: true,
  agentd: { status: "unprobed" }, embedded: { available: true, version: "1.26.0", matchesInstalled: false }, ...over,
});

// A computer without WSL was told to install it and
// left there; and with several distributions, which one should be a choice.
describe("what a computer needs before its Agents can be reached", () => {
  it("is one step at a time, in the order it is needed", () => {
    expect(setupStep(host({ presence: "missingWsl", distros: [] }), "", true)).toEqual({ kind: "no_wsl_program" });
    expect(setupStep(host({ presence: "notInstalled", distros: [] }), "", true)).toEqual({ kind: "install_wsl" });
    expect(setupStep(host({ presence: "noDistros", distros: [] }), "", true)).toEqual({ kind: "install_distribution" });
  });

  it("is nothing where WSL has the one distribution, first start or not", () => {
    expect(setupStep(host({}), "", true)).toBeUndefined();
    expect(setupStep(host({}), "", false)).toBeUndefined();
    expect(setupStep(host({}), "Ubuntu", false)).toBeUndefined();
  });

  it("asks which distribution on a first start that has several", () => {
    const several = host({ distros: [distro("Ubuntu", true), distro("Debian"), distro("Ubuntu-22.04")] });
    expect(setupStep(several, "", true)).toEqual({ kind: "choose_distribution", distros: several.distros });
    // A desktop that has run before goes on with what it used; one that chose is not asked again.
    expect(setupStep(several, "", false)).toBeUndefined();
    expect(setupStep(several, "Debian", true)).toBeUndefined();
  });

  it("does not count Docker Desktop's own distributions as a choice, or as a Linux to work in", () => {
    const withDocker = host({ distros: [distro("Ubuntu", true), distro("docker-desktop"), distro("docker-desktop-data")] });
    expect(setupStep(withDocker, "", true)).toBeUndefined();
    const onlyDocker = host({ distros: [distro("docker-desktop", true), distro("docker-desktop-data")], defaultDistro: "docker-desktop" });
    expect(setupStep(onlyDocker, "", false)).toEqual({ kind: "install_distribution" });
  });

  it("asks again when the chosen distribution is gone, whenever that is found", () => {
    const gone = host({ distros: [distro("Debian", true), distro("Ubuntu-22.04")], selectedDistro: "Ubuntu", selectedDistroFound: false });
    expect(setupStep(gone, "Ubuntu", false)).toEqual({ kind: "choose_distribution", distros: gone.distros, missing: "Ubuntu" });
  });

  it("is nothing on a computer that runs its Agents itself, before a check, or when the check failed", () => {
    expect(setupStep(host({ hostKind: "native", distros: [] }), "", true)).toBeUndefined();
    expect(setupStep(undefined, "", true)).toBeUndefined();
    // A failed check is reported as it always was; it is not a step to take.
    expect(setupStep(host({ presence: "probeFailed", distros: [] }), "", true)).toBeUndefined();
  });
});

/** A new Windows desktop is asked where its Agents run only where WSL could carry them. */
describe("WSL a person could work in", () => {
  it("has a distribution of its own, not only Docker's", () => {
    expect(wslUsable(host({}))).toBe(true);
    expect(wslUsable(host({ distros: [distro("docker-desktop")] }))).toBe(false);
    expect(wslUsable(host({ presence: "notInstalled", distros: [] }))).toBe(false);
    expect(wslUsable(undefined)).toBe(false);
    // The Windows service's own status says nothing of WSL.
    expect(wslUsable(host({ hostKind: "windows" }))).toBe(false);
  });

  it("asks nothing of WSL while the Agents run on Windows", () => {
    expect(setupStep(host({ hostKind: "windows", presence: "available", distros: [] }), "", true)).toBeUndefined();
  });
});

