/**
 * Turn what the folder picker returned into a path the Agents can use.
 *
 * On Windows those are two different namespaces: the picker speaks drive
 * letters and UNC, the Agents speak the Linux filesystem inside WSL, and one
 * has to be translated into the other. On a native host they are the same
 * namespace, so there is nothing to translate -- and translating anyway is what
 * once made the picker refuse every folder on Linux and ask for one inside WSL.
 *
 * This stays in the desktop host. `agentd` receives Agent-namespace paths only
 * and has no idea a drive letter exists.
 */
const MAX_AGENT_PATH_BYTES = 4096;

/**
 * The distro a picked `\\wsl.localhost\<distro>\...` folder must be in: the
 * one named in the settings, else the one the service was started in, else
 * WSL's default now. Blank settings used to accept any distro's folder and
 * turn it into this distro's path of the same name.
 */
export function pickerDistro(setting: string | undefined, service: string | undefined, currentDefault: string | undefined): string | undefined {
  return setting?.trim() || service || currentDefault;
}

export function workspaceToAgentPath(
  platform: NodeJS.Platform | string,
  path: string,
  distro: string | undefined,
): { ok: true; path: string } | { ok: false; message: string } {
  if (platform !== "win32") return { ok: true, path };
  return windowsWorkspaceToAgentPath(path, distro);
}

export function windowsWorkspaceToAgentPath(
  raw: string,
  distro: string | undefined,
): { ok: true; path: string } | { ok: false; message: string } {
  let path = raw;
  if (path.startsWith("\\\\?\\UNC\\")) {
    path = `\\\\${path.slice("\\\\?\\UNC\\".length)}`;
  } else if (path.startsWith("\\\\?\\")) {
    path = path.slice("\\\\?\\".length);
  }
  const normalized = path.replaceAll("/", "\\");
  let agentPath: string;
  const uncPrefix = normalized.startsWith("\\\\wsl.localhost\\")
    ? "\\\\wsl.localhost\\"
    : normalized.startsWith("\\\\wsl$\\")
      ? "\\\\wsl$\\"
      : undefined;
  if (uncPrefix) {
    const rest = normalized.slice(uncPrefix.length);
    const at = rest.indexOf("\\");
    const selectedDistro = at === -1 ? rest : rest.slice(0, at);
    const suffix = at === -1 ? "" : rest.slice(at + 1);
    const expected = distro?.trim();
    if (expected && selectedDistro.toLowerCase() !== expected.toLowerCase()) {
      return {
        ok: false,
        message: `Selected WSL distro ${selectedDistro}, but Synchord is connected to ${expected}. Choose a folder in ${expected}.`,
      };
    }
    agentPath = `/${suffix.replaceAll("\\", "/").replace(/^\/+/, "")}`;
  } else if (normalized.length >= 2 && normalized[1] === ":") {
    const drive = normalized[0].toLowerCase();
    if (!/^[a-z]$/.test(drive)) {
      return { ok: false, message: "The selected Windows folder does not have a drive-letter path." };
    }
    const suffix = normalized.slice(2).replaceAll("\\", "/");
    agentPath = `/mnt/${drive}/${suffix.replace(/^\/+/, "")}`;
  } else {
    return { ok: false, message: "Choose a Windows drive folder or a folder under \\\\wsl.localhost." };
  }
  agentPath = agentPath.replace(/\/+$/, "");
  if (agentPath === "") agentPath = "/";
  if (Buffer.byteLength(agentPath, "utf8") > MAX_AGENT_PATH_BYTES || agentPath.includes("\0")) {
    return { ok: false, message: "The selected workspace path is too long or invalid." };
  }
  return { ok: true, path: agentPath };
}

/**
 * A picked folder for the Windows service: already
 * in the Agents' namespace, so it stays as Windows names it, without the
 * `\\?\` prefix. A folder inside WSL is refused unless `allowWsl`: the New
 * project card keeps one chosen on This computer a Windows project, saying
 * what it costs; elsewhere it is WSL's to work in.
 */
export function windowsServiceWorkspacePath(raw: string, options: { allowWsl?: boolean } = {}): { ok: true; path: string } | { ok: false; message: string } {
  let path = raw;
  if (path.startsWith("\\\\?\\UNC\\")) {
    path = `\\\\${path.slice("\\\\?\\UNC\\".length)}`;
  } else if (path.startsWith("\\\\?\\")) {
    path = path.slice("\\\\?\\".length);
  }
  path = path.replaceAll("/", "\\");
  const lower = path.toLowerCase();
  if (!options.allowWsl && (lower.startsWith("\\\\wsl.localhost\\") || lower.startsWith("\\\\wsl$\\"))) {
    return { ok: false, message: "This folder is inside WSL. Run the Agents in WSL (Settings, Environment) to work in it." };
  }
  if (!/^[A-Za-z]:\\/.test(path) && !/^\\\\[^\\]+\\[^\\]+/.test(path)) {
    return { ok: false, message: "Choose a folder on a drive or a network share." };
  }
  path = path.replace(/\\+$/, "");
  if (/^[A-Za-z]:$/.test(path)) path = `${path}\\`;
  if (Buffer.byteLength(path, "utf8") > MAX_AGENT_PATH_BYTES || path.includes("\0")) {
    return { ok: false, message: "The selected workspace path is too long or invalid." };
  }
  return { ok: true, path };
}
