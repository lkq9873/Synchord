/**
 * Where the desktop finds a file a service named in its Agent namespace, for
 * the one file the host opens for the Agents: Claude Code's `/insights` report
 * (`usage-data/report.html` under its configuration folder). A Windows
 * service names Windows paths; a WSL service names Linux ones, which Windows
 * reaches on its own drive (`/mnt/d/…` is `D:\…`) or through the distro's
 * share (`\\wsl.localhost\<distro>\…`). On Linux the service's paths are the
 * desktop's own.
 */
export function hostPathOfAgentPath(platform: NodeJS.Platform, agentPath: string, distro: string | undefined): string | undefined {
  if (!agentPath || agentPath.includes("\0")) return undefined;
  if (platform !== "win32") return agentPath.startsWith("/") ? agentPath : undefined;
  if (/^[A-Za-z]:[\\/]/.test(agentPath)) return agentPath.replace(/\//g, "\\");
  if (!agentPath.startsWith("/")) return undefined;
  const drive = /^\/mnt\/([A-Za-z])(\/.*)?$/.exec(agentPath);
  if (drive) return `${drive[1].toUpperCase()}:${(drive[2] ?? "/").replace(/\//g, "\\")}`;
  if (!distro || /[\\/]/.test(distro)) return undefined;
  return `\\\\wsl.localhost\\${distro}${agentPath.replace(/\//g, "\\")}`;
}

/** Claude Code's `/insights` report, and nothing else the service could name. */
export function isClaudeInsightsReport(path: string): boolean {
  return /[\\/]usage-data[\\/]report\.html$/i.test(path) && !/[\\/]\.\.(?:[\\/]|$)/.test(path);
}
