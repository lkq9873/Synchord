import {
  desktopHostKind,
  invokeHost,
  invokeOptionalHost,
  listenHost,
  type Unlisten,
} from "./desktopHost";
import {
  COMPANION_WINDOW_LIMITS,
  type CompanionDroppedFile,
  type EditMenuWords,
  type CompanionAnchor,
  type CompanionPlace,
  type DesktopEventPayload,
  type AgentBrowserSetting,
  type AgentEnvironmentChoice,
  type AgentEnvironmentSetting,
  type AgentdExitEvent,
  type AgentdNotificationEvent,
  type AgentdRequestEvent,
  type AgentdServices,
  type AgentEnvironment,
  type ConnectAgentdRequest,
  type ProbeWslHostRequest,
  type RpcId,
  type WindowBehaviorSetting,
  type WindowsToolSetting,
} from "./desktopHostContract";
import type { AgentdInitializeResponse } from "./generated/AgentdInitializeResponse";
import { EMPTY_MACHINE_STATUS, type MachineStatus } from "./machineStatus";
import type { WslHostStatus } from "./wslHost";

export type {
  AgentdExitEvent,
  AgentdNotificationEvent,
  AgentdRequestEvent,
  ConnectAgentdRequest,
  ProbeWslHostRequest,
  RpcId,
};

export type UnlistenFn = Unlisten;

export { desktopHostKind };

export function connectAgentd(
  request: ConnectAgentdRequest,
): Promise<AgentdInitializeResponse> {
  return invokeHost("connectAgentd", request);
}

export function disconnectAgentd(): Promise<void> {
  return invokeHost("disconnectAgentd", undefined);
}

/**
 * A call to the service. `serviceId`: the durable service it is for, when
 * the caller knows (a project's `environment.serviceId`); without it the
 * host sends it to the service that reported what it names, or the one in
 * front.
 */
export function callAgentd<T>(method: string, params: unknown, serviceId?: string): Promise<T> {
  return invokeHost("callAgentd", { method, params, ...(serviceId ? { serviceId } : {}) }) as Promise<T>;
}

/** The services this desktop runs; one, outside a desktop that runs both. */
export function agentdServices(): Promise<AgentdServices> {
  return invokeOptionalHost("agentdServices", undefined, { dual: false, services: [] });
}

/** Starts the side not in front again. */
export function connectAgentdService(side: AgentEnvironment): Promise<AgentdServices> {
  return invokeHost("connectAgentdService", { side });
}

export async function listenAgentdServices(onServices: (services: AgentdServices) => void): Promise<UnlistenFn> {
  return await listenHost("agentd-services", onServices);
}

/** Answers a reverse request; with the host's keys for it when it gave any,
 *  so the answer cannot settle another request (`agentdRequests.ts`). */
export function respondAgentdRequest(id: RpcId, result: unknown, keys?: { requestId?: string; connectionId?: string }): Promise<void> {
  return invokeHost("respondAgentdRequest", {
    id, result,
    ...(keys?.requestId ? { requestId: keys.requestId } : {}),
    ...(keys?.connectionId ? { connectionId: keys.connectionId } : {}),
  });
}

/** `environment`: with both services running, the side the folder is for. */
/** Text saved where the person chooses in the system's Save dialog; the path, or null when cancelled. */
export function saveTextFile(defaultName: string, text: string): Promise<string | null> {
  return invokeHost("saveTextFile", { defaultName, text });
}

/** Claude Code's `/insights` report for a conversation, opened in the person's browser; `opened` is false where none is written yet. */
export function openClaudeInsightsReport(sessionId: string): Promise<{ opened: boolean }> {
  return invokeHost("openClaudeInsightsReport", { sessionId });
}

export function pickWorkspacePath(distro?: string, environment?: AgentEnvironment, asIs = false): Promise<string | null> {
  return invokeHost("pickWorkspacePath", { distro, ...(environment ? { environment } : {}), ...(asIs ? { asIs } : {}) });
}

/** Where a folder another desktop app recorded is, for the Agents; outside a Windows desktop host it cannot be said (no reason: the caller says it). */
export async function agentWorkspacePath(path: string, environment?: AgentEnvironment): Promise<{ ok: true; path: string } | { ok: false; message: string }> {
  return await invokeOptionalHost("agentWorkspacePath", { path, ...(environment ? { environment } : {}) }, { ok: false, message: "" });
}

export function probeWslHost(request: ProbeWslHostRequest): Promise<WslHostStatus> {
  return invokeHost("probeWslHost", request);
}

export function installEmbeddedAgentd(request: ProbeWslHostRequest): Promise<WslHostStatus> {
  return invokeHost("installEmbeddedAgentd", request);
}

/** Where the Agents run, Windows or WSL; outside a Windows desktop there is no choice. */
export function agentEnvironment(): Promise<AgentEnvironmentSetting> {
  return invokeOptionalHost("agentEnvironment", undefined, { available: false, windowsService: false });
}

/** Saves where the Agents run; the next connection starts there. */
export function setAgentEnvironment(environment: AgentEnvironmentChoice): Promise<AgentEnvironmentSetting> {
  return invokeHost("setAgentEnvironment", { environment });
}

/** Starts Windows' own installer, for WSL or for a distribution; it runs in its own window and is not waited for. */
export function installWsl(kind: "wsl" | "distribution"): Promise<{ started: boolean; detail?: string }> {
  return invokeHost("installWsl", { kind });
}

export async function publishMachineStatus(status: MachineStatus): Promise<void> {
  // Node tests and non-desktop Vite previews do not host the companion projection.
  await invokeOptionalHost("publishMachineStatus", status, undefined);
}

export function getMachineStatus(): Promise<MachineStatus> {
  return invokeOptionalHost("getMachineStatus", undefined, EMPTY_MACHINE_STATUS);
}

export async function setCompanionVisible(visible: boolean): Promise<void> {
  // The companion window exists only inside a desktop host.
  await invokeOptionalHost("setCompanionVisible", { visible }, undefined);
}

export async function companionOpenSession(sessionId: string): Promise<void> {
  // Navigation remains a no-op outside a desktop host.
  await invokeOptionalHost("companionOpenSession", { sessionId }, undefined);
}

export async function companionDrag(drag: number, dx: number, dy: number): Promise<void> {
  // A frameless window moves when its host is told how far the pet has gone
  // since this drag began.
  await invokeOptionalHost("companionDrag", { drag, dx, dy }, undefined);
}

/** Sizes the companion window to what its pet takes, keeping `anchor` where it is; a size outside the host's limits is brought within them. */
export async function companionLayout(width: number, height: number, anchor?: CompanionAnchor): Promise<void> {
  const fit = (value: number, [least, most]: readonly [number, number]) => Math.min(most, Math.max(least, Math.ceil(value)));
  await invokeOptionalHost("companionLayout", { width: fit(width, COMPANION_WINDOW_LIMITS.width), height: fit(height, COMPANION_WINDOW_LIMITS.height), ...(anchor ? { anchor } : {}) }, undefined);
}

/** Lets clicks through the companion window where nothing of the companion is under the pointer, or takes them back. */
export async function companionPointerThrough(through: boolean): Promise<void> {
  await invokeOptionalHost("companionPointerThrough", { through }, undefined);
}

/** Brings the workbench forward (a double click on the pet). */
export async function companionShowWorkbench(): Promise<void> {
  await invokeOptionalHost("companionShowWorkbench", undefined, undefined);
}

/** Moves the companion within its screen's work area, for its walks and throws: where it stands now, or null where it may not move. */
export async function companionNudge(dx: number, dy: number): Promise<CompanionPlace | null> {
  return invokeOptionalHost("companionNudge", { dx, dy }, null);
}

/** Where the companion stands and its screen's work area, moving nothing; null off every screen or without a host. */
export async function companionPlace(): Promise<CompanionPlace | null> {
  return invokeOptionalHost("companionPlace", undefined, null);
}

/** Words for a conversation the companion shows; the workbench sends or queues them. */
export async function companionReply(sessionId: string, text: string): Promise<void> {
  await invokeOptionalHost("companionReply", { sessionId, text }, undefined);
}

/** An option of an approval the companion shows; the workbench answers it. */
export async function companionAnswerApproval(sessionId: string, approvalId: string, optionId: string): Promise<void> {
  await invokeOptionalHost("companionAnswerApproval", { sessionId, approvalId, optionId }, undefined);
}

/** Files dropped on the companion, for a conversation's composer; never sent by themselves. */
export async function companionDropFiles(sessionId: string | undefined, files: CompanionDroppedFile[]): Promise<void> {
  await invokeOptionalHost("companionDropFiles", { ...(sessionId ? { sessionId } : {}), files }, undefined);
}

/** Seconds since the keyboard or pointer was last used; none outside a desktop host. */
export async function systemIdleSeconds(): Promise<number | undefined> {
  const seconds = await invokeOptionalHost("systemIdleSeconds", undefined, -1);
  return seconds < 0 ? undefined : seconds;
}

/** The computer account's name, where a desktop host can say it. */
export async function systemUserName(): Promise<string | null> {
  return await invokeOptionalHost("systemUserName", undefined, null);
}

/** Running on behind the notification area's icon; outside a Windows desktop host it is not offered. */
export async function windowBehavior(): Promise<WindowBehaviorSetting> {
  return await invokeOptionalHost("windowBehavior", undefined, { available: false, closeToTray: false });
}

export async function setWindowBehavior(change: { closeToTray?: boolean; trayLabels?: { open: string; quit: string }; editLabels?: EditMenuWords }): Promise<WindowBehaviorSetting> {
  return await invokeOptionalHost("setWindowBehavior", change, { available: false, closeToTray: false });
}

/** Other homes to read Agents' usage records from; none outside a Windows desktop. */
export async function usageHomes(): Promise<string[]> {
  return await invokeOptionalHost("usageHomes", undefined, []);
}

/** The Windows tool's switch; outside a Windows desktop host it is not offered. */
export async function windowsToolSetting(): Promise<WindowsToolSetting> {
  return await invokeOptionalHost("windowsTool", undefined, { available: false, enabled: false });
}

export async function setWindowsToolEnabled(enabled: boolean): Promise<WindowsToolSetting> {
  return await invokeOptionalHost("setWindowsTool", { enabled }, { available: false, enabled: false });
}

/** Antigravity's browser subagent's browser; outside a desktop host there is none. */
export async function agentBrowserSetting(): Promise<AgentBrowserSetting> {
  return await invokeOptionalHost("agentBrowser", undefined, { available: false, visible: false });
}

export async function setAgentBrowserVisible(visible: boolean): Promise<AgentBrowserSetting> {
  return await invokeOptionalHost("setAgentBrowser", { visible }, { available: false, visible: false });
}

export async function companionMenu(open: string, close: string): Promise<void> {
  // The pet's menu is the host's own; outside a desktop host there is none.
  await invokeOptionalHost("companionMenu", { open, close }, undefined);
}

export async function listenCompanionClosed(onClosed: () => void): Promise<UnlistenFn> {
  try {
    return await listenHost("companion-closed", () => onClosed());
  } catch {
    return () => undefined;
  }
}

export async function listenCompanionMoved(
  onMoved: (position: { x: number; y: number }) => void,
): Promise<UnlistenFn> {
  try {
    return await listenHost("companion-moved", onMoved);
  } catch {
    return () => undefined;
  }
}

export async function listenCompanionStatus(
  onStatus: (status: MachineStatus) => void,
): Promise<UnlistenFn> {
  try {
    return await listenHost("machine-status", onStatus);
  } catch {
    return () => undefined;
  }
}

export async function listenCompanionOpenSession(
  onOpen: (sessionId: string) => void,
): Promise<UnlistenFn> {
  try {
    return await listenHost("companion-open-session", onOpen);
  } catch {
    return () => undefined;
  }
}

/** What the companion asked of the workbench: words, an answer, files. */
export async function listenCompanionRequests(handlers: {
  reply: (request: DesktopEventPayload<"companion-reply">) => void;
  answer: (request: DesktopEventPayload<"companion-answer-approval">) => void;
  drop: (request: DesktopEventPayload<"companion-drop-files">) => void;
}): Promise<UnlistenFn> {
  try {
    const stops = await Promise.all([
      listenHost("companion-reply", handlers.reply),
      listenHost("companion-answer-approval", handlers.answer),
      listenHost("companion-drop-files", handlers.drop),
    ]);
    return () => stops.forEach((stop) => stop());
  } catch {
    return () => undefined;
  }
}

export async function listenAgentdNotifications(
  onNotification: (event: AgentdNotificationEvent) => void,
): Promise<UnlistenFn> {
  return await listenHost("agentd-notification", onNotification);
}

export async function listenAgentd(
  onRequest: (event: AgentdRequestEvent) => void,
  onNotification: (event: AgentdNotificationEvent) => void,
  onExit: (event: AgentdExitEvent) => void,
  onStderr: (line: string) => void,
): Promise<UnlistenFn> {
  const unlisten = await Promise.all([
    listenHost("agentd-request", onRequest),
    listenHost("agentd-notification", onNotification),
    listenHost("agentd-exit", onExit),
    listenHost("agentd-stderr", onStderr),
  ]);
  return () => unlisten.forEach((stop) => stop());
}
