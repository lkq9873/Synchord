/**
 * Both services at once, as the workbench says it: each project runs on its own side -- Windows itself, or WSL --
 * and the host sends what belongs to one to its service. These are the
 * workbench's words and choices for that; the routing is the host's.
 */
import type { AgentdServices, AgentdServiceStatus, AgentEnvironment } from "./desktopHostContract";
import type { DurableProject } from "./generated/DurableProject";

/** A side as the person knows it: Windows, or WSL with its distribution. */
export function sideName(environment: { kind: string; distribution?: string } | undefined, wslName = "WSL"): string | undefined {
  if (environment?.kind === "windows") return "Windows";
  if (environment?.kind === "wsl") return environment.distribution ? `WSL · ${environment.distribution}` : wslName;
  return undefined;
}

/**
 * Each project's side, by its folder, for the list's headings: said only
 * where the list holds projects of both sides (one side's alone needs no
 * word), and only short -- the folder menu says the distribution.
 */
export function projectSides(projects: readonly DurableProject[], dual: boolean): Map<string, string> {
  const sides = new Map<string, string>();
  if (!dual) return sides;
  const kinds = new Set(projects.map((project) => project.environment?.kind).filter((kind) => kind === "windows" || kind === "wsl"));
  if (kinds.size < 2) return sides;
  for (const project of projects) {
    if (project.environment?.kind === "windows") sides.set(project.workspacePath, "Windows");
    else if (project.environment?.kind === "wsl") sides.set(project.workspacePath, "WSL");
  }
  return sides;
}

/** The side a folder runs on, as it is written: `C:\…` and `\\server\…` are Windows', `/…` the Linux side's. */
export function pathSide(path: string | undefined): AgentEnvironment | undefined {
  if (!path) return undefined;
  if (/^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\")) return "windows";
  if (path.startsWith("/")) return "wsl";
  return undefined;
}

/**
 * Both sides while both services are set up, the default first, each with how
 * its service is now: one not connected is still named, to be connected; with one service there are none.
 */
export function configuredSides(services: AgentdServices | undefined, wslName: string): { environment: AgentEnvironment; name: string; state: AgentdServiceStatus["state"] }[] {
  if (!services?.dual) return [];
  return services.services
    .filter((service) => service.side === "windows" || service.side === "wsl")
    .map((service) => ({
      environment: service.side as AgentEnvironment,
      name: service.side === "windows" ? "Windows" : sideName(service.environment, wslName) ?? wslName,
      state: service.state,
    }));
}

/** The sides a folder can be opened on now, the default first: each one connected. */
export function openableSides(services: AgentdServices | undefined, wslName: string): { environment: AgentEnvironment; name: string }[] {
  return configuredSides(services, wslName).filter((side) => side.state === "connected").map(({ environment, name }) => ({ environment, name }));
}

/**
 * The durable service a project runs on, when it is not the one in front:
 * a conversation started there takes that side's Agents, and the calls for
 * it go there.
 */
export function otherSideService(project: Pick<DurableProject, "environment"> | undefined, services: AgentdServices | undefined): string | undefined {
  if (!services?.dual || !project?.environment) return undefined;
  const primary = services.services.find((service) => service.primary);
  if (!primary?.serviceId || project.environment.serviceId === primary.serviceId) return undefined;
  return project.environment.serviceId;
}

/**
 * The durable service a conversation runs on, when it is not the one in
 * front: its project's, or, for one whose folder is in no project (one
 * started without a project), the side its folder is written for.
 */
export function sessionOtherSideService(workspacePath: string, projects: readonly Pick<DurableProject, "workspacePath" | "environment">[] | undefined,
  services: AgentdServices | undefined): string | undefined {
  if (!services?.dual) return undefined;
  const project = projects?.find((each) => each.workspacePath === workspacePath);
  if (project) return otherSideService(project, services);
  const side = pathSide(workspacePath);
  const service = services.services.find((each) => each.side === side);
  return service && !service.primary ? service.serviceId : undefined;
}

/** The connected sides not in front, by durable service. */
export function otherServiceIds(services: AgentdServices | undefined): Set<string> {
  return new Set((services?.services ?? []).filter((service) => !service.primary && service.state === "connected" && service.serviceId).map((service) => service.serviceId!));
}
