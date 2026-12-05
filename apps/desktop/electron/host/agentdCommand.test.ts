import { afterEach, describe, expect, it } from "vitest";

import { AGENTD_PROBE_SCRIPT, AGENT_DISCOVERY_PROLOGUE, agentdSpawnPlan, setServiceHome, setWindowsService, windowsServiceEnv, wslScriptPlan } from "./agentdCommand";

/**
 * Which Agents are discoverable at all.
 *
 * The prologue is not decoration: without it the shell that starts `agentd` --
 * non-login on both hosts -- has none of the Agents on `PATH`, because nvm and
 * every other version manager set theirs up in `.bashrc`. It became one helper
 * instead of four near-identical blocks because of a reported defect: a
 * reinstalled Codex landed in a node directory that Claude's list searched and
 * Codex's did not, so one Agent read "Not installed" while its neighbour in the
 * same directory worked.
 *
 * This was compared byte for byte against the retired Rust host, which held the
 * other copy of the prologue. With that copy gone there is nothing to compare
 * against, so the content is asserted directly -- an Agent dropped from the
 * list is still a silent "Not installed" for whoever installed it that way.
 */
describe("the Agent discovery prologue", () => {
  it("still looks for every built-in Agent, in both node prefixes", () => {
    for (const [bin, variable] of [
      ["codex", "SYNCHORD_CODEX_PATH"],
      ["claude", "SYNCHORD_CLAUDE_PATH"],
      ["muse", "SYNCHORD_MUSE_PATH"],
      ["grok", "SYNCHORD_GROK_PATH"],
    ]) {
      expect(AGENT_DISCOVERY_PROLOGUE, `${bin} has no discovery fallback`).toContain(
        `synchord_find ${variable} ${bin} `,
      );
    }
    // Copilot was removed on 2026-09-23; nothing should go looking for it.
    expect(AGENT_DISCOVERY_PROLOGUE).not.toContain("SYNCHORD_COPILOT_PATH");
    // Antigravity runs on its desktop server, which agentd finds itself. Its
    // CLI was retired from Synchord in 1.10.0, so it is not looked for either.
    expect(AGENT_DISCOVERY_PROLOGUE).not.toContain("agy");
    expect(AGENT_DISCOVERY_PROLOGUE).not.toContain("SYNCHORD_ANTIGRAVITY_PATH");
    for (const agent of ["codex", "claude", "muse"]) {
      expect(AGENT_DISCOVERY_PROLOGUE).toContain(`.nvm/versions/node/*/bin/${agent}`);
      expect(AGENT_DISCOVERY_PROLOGUE).toContain(`.local/opt/node-*/bin/${agent}`);
    }
    expect(AGENT_DISCOVERY_PROLOGUE).toContain("/mnt/c/Users/*/.codex/bin/wsl/*/codex");
    expect(AGENT_DISCOVERY_PROLOGUE).toContain('$HOME"/.grok/bin/grok');
    expect(AGENT_DISCOVERY_PROLOGUE).toContain("SYNCHORD_POWERSHELL_PATH");
    // An explicitly set override wins over anything discovered.
    expect(AGENT_DISCOVERY_PROLOGUE).toContain('if eval "[ -n \\"\\${$var:-}\\" ]"; then return 0; fi');
  });

  it("probes agentd through the same login-shell PATH the connection uses", () => {
    // The probe has to answer for the environment `agentd` will actually start
    // in, or Settings reports a service the connection then cannot find.
    expect(AGENTD_PROBE_SCRIPT).toContain('PATH="$HOME/.local/bin:$PATH"');
    expect(AGENTD_PROBE_SCRIPT).toContain("SYNCHORD_PROBE missing");
    expect(AGENTD_PROBE_SCRIPT).toContain("SYNCHORD_PROBE not_executable");
  });
});

describe("the spawn plan", () => {
  it("reaches the Agent machine through wsl.exe on Windows", () => {
    const plan = agentdSpawnPlan("win32", "Ubuntu", "/home/user/.local/bin/agentd");
    expect(plan.program).toBe("wsl.exe");
    expect(plan.args.slice(0, 2)).toEqual(["--distribution", "Ubuntu"]);
    expect(plan.args).toContain("--exec");
    expect(plan.args).toContain("/bin/sh");
    expect(plan.args.at(-1)).toBe("--stdio");
  });

  it("omits the distribution when none is chosen", () => {
    expect(agentdSpawnPlan("win32", undefined, "agentd").args).not.toContain("--distribution");
  });

  it("is already on the Agent machine on Linux", () => {
    const plan = agentdSpawnPlan("linux", "Ubuntu", "agentd");
    expect(plan.program).toBe("/bin/sh");
    // A distro means nothing here and must not change the command.
    expect(plan).toEqual(agentdSpawnPlan("linux", undefined, "agentd"));
  });

  /**
   * The path is an argument, never shell text.
   *
   * A workspace under `C:\Program Files` or a home directory with a quote in it
   * has to reach `agentd` intact, and interpolating it into the prologue would
   * make both of those into syntax.
   */
  it("passes the agentd path positionally, after the shell's own name", () => {
    for (const agentdPath of ["agentd", "/home/a b/'x'/agentd", "/home/user/Synchord/target/debug/agentd"]) {
      for (const platform of ["win32", "linux"]) {
        const plan = agentdSpawnPlan(platform, undefined, agentdPath);
        const at = plan.args.indexOf(AGENT_DISCOVERY_PROLOGUE);
        expect(at).toBeGreaterThanOrEqual(0);
        expect(plan.args[at + 1]).toBe("synchord");
        expect(plan.args[at + 2]).toBe(agentdPath);
        expect(plan.args[at + 3]).toBe("--stdio");
      }
    }
  });

  it("wraps the probe script the same way", () => {
    const plan = wslScriptPlan("Ubuntu", AGENTD_PROBE_SCRIPT, ["agentd"]);
    expect(plan.program).toBe("wsl.exe");
    expect(plan.args).toEqual(["--distribution", "Ubuntu", "--exec", "/bin/sh", "-c", AGENTD_PROBE_SCRIPT, "synchord", "agentd"]);
  });
});

/**
 * An acceptance run (a preview an agent drives) must not read or write anything of the person's on the Agent
 * machine: its service and its scripts start in a home of their own.
 */
describe("an acceptance run's home", () => {
  afterEach(() => setServiceHome(undefined));

  it("is where its service and its scripts start, as an argument of its own", () => {
    setServiceHome("/home/me/acceptance/run 1/home");
    const service = agentdSpawnPlan("win32", "Ubuntu", "/mnt/c/app/agentd");
    const at = service.args.indexOf("--exec");
    expect(service.args[at + 1]).toBe("/usr/bin/env");
    const home = service.args.indexOf("HOME=/home/me/acceptance/run 1/home");
    expect(service.args.slice(home, home + 3)).toEqual(["HOME=/home/me/acceptance/run 1/home", "/bin/sh", "-c"]);
    // Nothing inherited places its state anywhere but under that home.
    expect(service.args.slice(at + 2, home).join(" ")).toBe("-u SYNCHORD_STATE_DIR -u XDG_STATE_HOME -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME");
    expect(service.args.at(-1)).toBe("--stdio");
    const script = wslScriptPlan(undefined, AGENTD_PROBE_SCRIPT, ["agentd"]);
    expect(script.args.slice(0, 2)).toEqual(["--exec", "/usr/bin/env"]);
    expect(script.args).toContain("HOME=/home/me/acceptance/run 1/home");
    expect(agentdSpawnPlan("linux", undefined, "agentd")).toMatchObject({ program: "/usr/bin/env" });
  });

  it("changes nothing for any other run, and takes only an absolute path", () => {
    expect(agentdSpawnPlan("win32", undefined, "agentd").args).not.toContain("/usr/bin/env");
    expect(agentdSpawnPlan("linux", undefined, "agentd").program).toBe("/bin/sh");
    expect(() => setServiceHome("relative/home")).toThrow();
    expect(() => setServiceHome("/home/me\nHOME=/home/real")).toThrow();
    expect(agentdSpawnPlan("win32", undefined, "agentd").args).not.toContain("/usr/bin/env");
  });
});

/**
 * The Windows service: its own executable, started
 * without a shell or WSL, in the desktop's environment with a state folder of
 * its own.
 */
describe("the Windows service", () => {
  afterEach(() => setWindowsService(undefined));
  const base = { Path: "C:\\Windows;C:\\Users\\me\\.local\\bin", USERPROFILE: "C:\\Users\\me", LOCALAPPDATA: "C:\\Users\\me\\AppData\\Local", HOME: "C:\\Users\\me", Synchord_State_Dir: "C:\\elsewhere", CODEX_HOME: "C:\\codex" };

  it("is started directly with --stdio and nothing of WSL", () => {
    setWindowsService({ stateDir: "C:\\Users\\me\\AppData\\Local\\Synchord\\state" });
    const plan = agentdSpawnPlan("win32", "Ubuntu", "C:\\Program Files\\Synchord\\resources\\agentd.exe", "windows", base);
    expect(plan.program).toBe("C:\\Program Files\\Synchord\\resources\\agentd.exe");
    expect(plan.args).toEqual(["--stdio"]);
    // The person's own environment, so their Agents are found as their terminal finds them.
    expect(plan.env).toMatchObject({ Path: base.Path, USERPROFILE: base.USERPROFILE, HOME: base.HOME, CODEX_HOME: base.CODEX_HOME });
    // Its state folder is the one named, whatever the environment said (in any case).
    expect(plan.env?.SYNCHORD_STATE_DIR).toBe("C:\\Users\\me\\AppData\\Local\\Synchord\\state");
    expect(Object.keys(plan.env ?? {}).filter((key) => key.toUpperCase() === "SYNCHORD_STATE_DIR")).toEqual(["SYNCHORD_STATE_DIR"]);
  });

  it("gives an acceptance run's service a Windows home of its own", () => {
    const env = windowsServiceEnv(base, { stateDir: "D:\\run\\home\\AppData\\Local\\Synchord\\state", home: "D:\\run\\home" });
    expect(env).toMatchObject({ USERPROFILE: "D:\\run\\home", APPDATA: "D:\\run\\home\\AppData\\Roaming", LOCALAPPDATA: "D:\\run\\home\\AppData\\Local", Path: base.Path });
    expect(env.HOME).toBeUndefined();
    expect(env.CODEX_HOME).toBeUndefined();
  });

  it("is not started without its own state folder, nor anywhere but Windows", () => {
    expect(() => agentdSpawnPlan("win32", undefined, "C:\\agentd.exe", "windows", base)).toThrow(/state folder/);
    setWindowsService({ stateDir: "C:\\state" });
    expect(() => agentdSpawnPlan("linux", undefined, "C:\\agentd.exe", "windows", base)).toThrow();
    expect(() => setWindowsService({ stateDir: "/home/me/state" })).toThrow();
    expect(() => setWindowsService({ stateDir: "C:\\state", home: "relative" })).toThrow();
    // WSL is started as it always was.
    expect(agentdSpawnPlan("win32", undefined, "/mnt/c/app/agentd", "wsl").program).toBe("wsl.exe");
  });
});
