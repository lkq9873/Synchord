import { win32 } from "node:path";

import type { AgentEnvironment } from "../../src/desktopHostContract";

/**
 * How the desktop host starts `agentd`, and the shell prologue it starts it in.
 *
 * The prologue is copied verbatim from `agentd_bridge.rs`, deliberately. It is
 * not incidental text: a non-login shell -- which is what both `wsl.exe --exec`
 * and a desktop launcher give a process -- has none of the Agents on `PATH`,
 * because nvm and every other version manager set theirs up in `.bashrc`. The
 * comment in the Rust file records why this became one helper instead of four
 * near-identical blocks: a reinstalled Codex landed in a node directory that
 * Claude's list searched and Codex's did not, so one Agent read "Not installed"
 * while its neighbour in the same directory worked.
 *
 * Changing the host must not change which Agents are discoverable, so this
 * string and the Rust one are compared by a test rather than trusted to stay in
 * step by memory.
 */
export const AGENT_DISCOVERY_PROLOGUE = `PATH="$HOME/.local/bin:$PATH"
synchord_find() {
  var=$1; bin=$2; shift 2
  if eval "[ -n \\"\\\${$var:-}\\" ]"; then return 0; fi
  if command -v "$bin" >/dev/null 2>&1; then return 0; fi
  for candidate in "$@"; do
    if [ -x "$candidate" ]; then export "$var=$candidate"; return 0; fi
  done
}
synchord_find SYNCHORD_CODEX_PATH codex /mnt/c/Users/*/.codex/bin/wsl/*/codex "$HOME"/.local/opt/node-*/bin/codex "$HOME"/.nvm/versions/node/*/bin/codex
synchord_find SYNCHORD_CLAUDE_PATH claude "$HOME"/.local/opt/node-*/bin/claude "$HOME"/.nvm/versions/node/*/bin/claude
synchord_find SYNCHORD_MUSE_PATH muse "$HOME"/.local/opt/node-*/bin/muse "$HOME"/.nvm/versions/node/*/bin/muse
synchord_find SYNCHORD_GROK_PATH grok "$HOME"/.grok/bin/grok "$HOME"/.local/opt/node-*/bin/grok "$HOME"/.nvm/versions/node/*/bin/grok
synchord_find SYNCHORD_POWERSHELL_PATH pwsh "/mnt/c/Program Files/PowerShell/7/pwsh.exe" /mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe
exec "$@"
`;

/** The probe script `--version` runs under, so the answer describes the real path. */
export const AGENTD_PROBE_SCRIPT = `PATH="$HOME/.local/bin:$PATH"
bin="$1"
case "$bin" in
  /*) ;;
  *)
    resolved=$(command -v "$bin" 2>/dev/null) || { echo "SYNCHORD_PROBE missing"; exit 3; }
    bin="$resolved"
    ;;
esac
if [ ! -e "$bin" ]; then echo "SYNCHORD_PROBE missing"; exit 3; fi
if [ ! -x "$bin" ]; then echo "SYNCHORD_PROBE not_executable $bin"; exit 4; fi
echo "SYNCHORD_PROBE path $bin"
"$bin" --version
`;

/** Install the carried Linux service by piping it into the distro. */
export const AGENTD_INSTALL_SCRIPT = `set -e
dest="$HOME/.local/bin"
mkdir -p "$dest"
tmp="$dest/agentd.synchord-new"
trap 'rm -f "$tmp"' EXIT
cat > "$tmp"
if [ ! -s "$tmp" ]; then echo "SYNCHORD_INSTALL empty"; exit 6; fi
chmod 755 "$tmp"
mv -f "$tmp" "$dest/agentd"
trap - EXIT
echo "SYNCHORD_INSTALL path $dest/agentd"
"$dest/agentd" --version
`;

export interface SpawnPlan {
  program: string;
  args: string[];
  /** The child's whole environment, where it is not this process's. */
  env?: NodeJS.ProcessEnv;
}

/**
 * The Windows service's surroundings (the host
 * contract): a state directory apart from WSL's, and for an acceptance run a
 * Windows home of its own. Unset, the Windows service is not started.
 */
export interface WindowsService {
  stateDir: string;
  /** An acceptance run's Windows home, which the profile's folders point into. */
  home?: string;
}

let windowsService: WindowsService | undefined;

export function setWindowsService(service: WindowsService | undefined): void {
  for (const path of service ? [service.stateDir, service.home] : []) {
    if (path !== undefined && (!win32.isAbsolute(path) || !/^(?:[A-Za-z]:\\|\\\\)/.test(path) || path.length > 4096 || /[\0\r\n]/.test(path))) {
      throw new Error("The Windows service's folders are absolute Windows paths.");
    }
  }
  windowsService = service;
}

/** Windows' environment names have no case: `Path` is `PATH`. */
function withoutVariable(env: NodeJS.ProcessEnv, name: string): void {
  for (const key of Object.keys(env)) if (key.toUpperCase() === name) delete env[key];
}

/**
 * The environment the Windows service starts in: this desktop's own, so the
 * Agents are found where the person's terminal finds them, with the state
 * directory named. An acceptance run's profile folders are its home's, and
 * what would name an Agent's own folder elsewhere is taken out.
 */
export function windowsServiceEnv(base: NodeJS.ProcessEnv, service: WindowsService): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...base };
  for (const name of ["SYNCHORD_STATE_DIR", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"]) withoutVariable(env, name);
  if (service.home) {
    for (const name of ["HOME", "HOMEDRIVE", "HOMEPATH", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "CODEX_HOME", "CLAUDE_CONFIG_DIR", "GROK_HOME", "GEMINI_CLI_HOME"]) withoutVariable(env, name);
    env.USERPROFILE = service.home;
    env.APPDATA = win32.join(service.home, "AppData", "Roaming");
    env.LOCALAPPDATA = win32.join(service.home, "AppData", "Local");
  }
  env.SYNCHORD_STATE_DIR = service.stateDir;
  return env;
}

/**
 * The home directory an acceptance run's service and scripts are started
 * in, on the Agent machine: its own, so that nothing of the person's --
 * Synchord's state, an Agent's account, an Agent's own conversations -- is
 * read or written by a preview an agent drives. Unset for every other run.
 */
let serviceHome: string | undefined;

/** An absolute path on the Agent machine, or nothing. Anything else is refused. */
export function setServiceHome(home: string | undefined): void {
  if (home !== undefined && (!home.startsWith("/") || home.length > 4096 || /[\0\r\n]/.test(home))) {
    throw new Error("An acceptance run's home is an absolute path on the Agent machine.");
  }
  serviceHome = home;
}

/**
 * `env HOME=…` before the shell, as arguments of their own; nothing when no
 * home is set. What would place state somewhere other than under that home
 * is taken out of the environment with it.
 */
function inHome(command: string[]): string[] {
  if (!serviceHome) return command;
  const elsewhere = ["SYNCHORD_STATE_DIR", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"].flatMap((name) => ["-u", name]);
  return ["/usr/bin/env", ...elsewhere, `HOME=${serviceHome}`, ...command];
}

/**
 * Build the command that starts `agentd` and speaks JSON-RPC over its stdio.
 *
 * The two hosts differ in one wrapper and nothing else: Windows reaches the
 * Agent machine through `wsl.exe`, optionally naming a distribution, and Linux
 * already is it. Every element is a separate argv entry -- the agentd path and
 * the distro name are arguments, never interpolated into the script text, so a
 * path with a space or a quote in it cannot become shell syntax.
 */
export function agentdSpawnPlan(
  platform: NodeJS.Platform | string,
  distro: string | undefined,
  agentdPath: string,
  environment?: AgentEnvironment,
  base: NodeJS.ProcessEnv = process.env,
): SpawnPlan {
  // On Windows itself: the service's own executable, with no shell between
  // (`--stdio` is its only argument), and nothing of WSL.
  if (environment === "windows") {
    if (platform !== "win32") throw new Error("Only a Windows desktop runs the Windows service.");
    if (!windowsService) throw new Error("The Windows service has no state folder of its own here, so it is not started.");
    return { program: agentdPath, args: ["--stdio"], env: windowsServiceEnv(base, windowsService) };
  }
  if (platform === "win32") {
    const args: string[] = [];
    if (distro) args.push("--distribution", distro);
    args.push("--exec", ...inHome(["/bin/sh", "-c", AGENT_DISCOVERY_PROLOGUE, "synchord", agentdPath, "--stdio"]));
    return { program: "wsl.exe", args };
  }
  const [program, ...args] = inHome(["/bin/sh", "-c", AGENT_DISCOVERY_PROLOGUE, "synchord", agentdPath, "--stdio"]);
  return { program, args };
}

/** The same wrapper, for the probe and install scripts. */
export function wslScriptPlan(distro: string | undefined, script: string, args: string[]): SpawnPlan {
  const wrapped: string[] = [];
  if (distro) wrapped.push("--distribution", distro);
  wrapped.push("--exec", ...inHome(["/bin/sh", "-c", script, "synchord", ...args]));
  return { program: "wsl.exe", args: wrapped };
}
