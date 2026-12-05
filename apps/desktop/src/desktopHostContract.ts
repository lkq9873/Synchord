/**
 * The one boundary between the React workbench and whichever desktop host is
 * running it.
 *
 * The workbench once reached for its host's API directly in four places, so
 * "which host am I on" was answered four times and never written down. This
 * file is the answer in one place: a command list, an event list and the
 * payload each carries. A host implements the commands it has and says so about
 * the rest -- `DesktopHostUnavailable` is a real answer, and the reason the
 * workbench can run in a page with no host at all without quietly pretending an
 * action succeeded.
 *
 * Nothing here imports Electron or Node. The preload bundle, the main process
 * and the renderer all read this same file, so a command that exists on one
 * side and not the other is a type error rather than a silent no-op.
 */
import type { AgentdInitializeResponse } from "./generated/AgentdInitializeResponse";
import type { AgentKind } from "./generated/AgentKind";
import type { NativeHistoryOffer } from "./generated/NativeHistoryOffer";
import type { MachineStatus } from "./machineStatus";
import type { WslHostStatus } from "./wslHost";
import { PHONE_LOCAL_COMMANDS, type PhoneConfiguration, type PhoneLocalStatus, type PhonePairingCode, type PhoneDesktopRequest, type PhoneWorkflowSummary, type PhoneWorkflowStop, type PhoneFcmImport } from "./phoneContract";

/** Which host is under the workbench, or `absent` in a plain browser/test page. */
export type DesktopHostKind = "electron" | "absent";

/**
 * Which window this code is running in.
 *
 * The workbench owns sessions; the companion deliberately does not, and must
 * not be handed the session bridge. A surface is assigned by the host when it
 * creates the window, never claimed by the page. (The Chat window was a third
 * surface until the web apps moved into the workbench's panel)
 */
export type DesktopSurface = "workbench" | "companion";

export type RpcId = number | string;

export interface ConnectAgentdRequest {
  distro?: string;
  agentdPath: string;
}

export interface CallAgentdRequest {
  method: string;
  params: unknown;
  /**
   * The durable service the call is for, when the caller knows (a project's
   * `environment.serviceId`). Without it the host sends the call to the
   * service that reported what it names, or the one in front.
   */
  serviceId?: string;
}

/** Which side a service runs on: Windows' own, WSL, or the one local service elsewhere. */
export type AgentdServiceSide = "wsl" | "windows" | "local";

/** One service as the host runs it. */
export interface AgentdServiceStatus {
  side: AgentdServiceSide;
  /** The side chosen for where Agents run: what has no owner of its own is asked there. */
  primary: boolean;
  state: "disconnected" | "connecting" | "connected" | "failed";
  serviceId?: string;
  environment?: { kind: "windows" | "wsl" | "linux"; distribution?: string };
  /** The last attempt's failure, encoded as a connect failure. */
  failure?: string;
  /** What its service said of the Agents' own histories on connecting: History lists both sides'. */
  nativeHistoryAgents?: AgentKind[];
  nativeHistory?: NativeHistoryOffer[];
}

/** Whether both services run at once, and how each is. */
export interface AgentdServices {
  dual: boolean;
  services: AgentdServiceStatus[];
}

export interface RespondAgentdRequest {
  /** Optional for old workbenches; upgraded queues carry both generation keys. */
  requestId?: string;
  connectionId?: string;
  id: RpcId;
  result: unknown;
}

export interface ProbeWslHostRequest {
  distro?: string;
  agentdPath: string;
}

/**
 * Where a Windows desktop runs the Agents: in WSL, through `wsl.exe`, or on
 * Windows itself, with the Windows service the installer carries. A desktop on any other system runs them where it
 * is and has no such choice.
 */
export type AgentEnvironment = "wsl" | "windows";

/** As saved: `ask` while a new desktop's person has not chosen yet. */
export type AgentEnvironmentChoice = AgentEnvironment | "ask";

export interface AgentEnvironmentSetting {
  /** A Windows desktop: the choice exists. */
  available: boolean;
  /**
   * As saved; absent on a desktop that has not been asked, which the
   * workbench settles once (one that ran before Windows could carry the
   * Agents stays in WSL).
   */
  chosen?: AgentEnvironmentChoice;
  /** This build carries the Windows service. */
  windowsService: boolean;
  /** The distribution the last WSL service ran in, to name WSL by. */
  wslDistro?: string;
}

/** The AI vendors' web apps the panel can open as tabs. */
export type WebAppId = "chatgpt" | "claude" | "gemini" | "grok" | "meta";

/** A web app tab's page, as the host reports it. */
export interface WebAppState {
  app: WebAppId;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  error?: string;
}

/** A web page the user opened in a panel tab, as the host reports it. */
export interface WebPageState {
  /** The host's id for the page, unique while the app runs. */
  page: string;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  error?: string;
  /** The page's zoom in percent, when it is not 100. */
  zoom?: number;
}

/** What a search in a page found: how many, and which one is selected. */
export interface WebPageFound {
  page: string;
  matches: number;
  active: number;
}

/** An element the user pointed out on one of their pages, to tell the Agent about. */
export interface WebPagePicked {
  tag: string;
  role: string;
  /** What the page calls it: its label, alt text, title or text. */
  name?: string;
  text?: string;
  selector: string;
  url: string;
  title: string;
}

/** A key the page had that is the workbench's: find (Ctrl+F), or the address bar (Ctrl+L). */
export interface WebPageKey {
  page: string;
  key: "find" | "address";
}

/** A file one of the user's web pages downloaded into the Downloads folder. */
export interface WebDownload {
  id: string;
  /** The name it was saved under, which may differ from the site's. */
  filename: string;
  url: string;
  state: "progressing" | "completed" | "cancelled" | "interrupted";
  receivedBytes: number;
  /** 0 when the site did not say. */
  totalBytes: number;
  startedAtMs: number;
}

/** One visit in the history of the user's web pages, newest first. */
export interface WebHistoryEntry {
  url: string;
  title: string;
  visitedAtMs: number;
}

/**
 * A companion's set downloaded when she is chosen (companionPacks.ts): on this
 * computer, on its way, stopped by a failure, or not fetched.
 */
export interface CompanionPackStatus {
  pet: string;
  state: "absent" | "downloading" | "ready" | "failed";
  /** The set's size and what of it has arrived, in bytes. */
  bytes: number;
  received: number;
  /** Why the last download stopped, where one failed. */
  error?: string;
}

/** The built-in browser's own settings (webBrowserSettings.ts). */
export interface WebBrowserSettings {
  /** A link followed in a conversation opens as a page of the panel, not in the person's browser. */
  linksInPanel: boolean;
  /** The pages forget their cookies, and so every sign-in, when Synchord quits. */
  cookiesUntilQuit: boolean;
  /** Origins the Agent reads and acts on in its browser without asking, in every conversation, newest first. */
  agentSites: string[];
}

/** A page opened a link in a new tab: the workbench adds the tab beside its opener. */
export interface WebPageOpenedEvent {
  page: WebPageState;
  /** The page whose link opened it; none for a link followed in the workbench. */
  opener?: string;
}

/**
 * The panel's own chords, Ctrl/Cmd+Shift+B for a new tab and +F for the full
 * view: a page the host draws in the panel has the keyboard while it is
 * focused, so the host hands these back.
 */
export type PanelShortcut = "new-tab" | "full-view";

/** Who is driving the embedded browser page right now. */
export type BrowserOwner = "user" | "agent";

export interface BrowserPageState {
  browserId: string;
  sessionId: string;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  /**
   * Increases whenever the page navigates, control changes or a stop is
   * issued. Element references carry it, so one from before any of those is
   * refused instead of landing on whatever now occupies that position.
   */
  generation: number;
  owner: BrowserOwner;
  error?: string;
  /** Set while this is a page of the user's own, lent to the conversation. */
  shared?: { page: string; origin: string; suspended: boolean };
}

export interface BrowserElement {
  ref: string;
  tag: string;
  role: string;
  name?: string;
  value?: string;
  editable: boolean;
  bounds: { x: number; y: number; width: number; height: number };
}

export interface BrowserSnapshot {
  state: BrowserPageState;
  /** What the page says right now, bounded. How a click's effect is observed. */
  text?: string;
  elements: BrowserElement[];
  omitted: number;
  viewport: { width: number; height: number };
}

export interface BrowserActionResult {
  state: BrowserPageState;
  value?: string;
}

export interface BrowserShot {
  state: BrowserPageState;
  dataUrl: string;
  width: number;
  height: number;
  bytes: number;
}

export interface PaneRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface AgentdRequestEvent {
  requestId?: string;
  connectionId?: string;
  /** With two services: every connection live when it was sent, joined by "+" (the hub's generation). */
  liveConnections?: string;
  id: RpcId;
  method: string;
  params: unknown;
}

export interface AgentdNotificationEvent {
  method: string;
  params: unknown;
}

export interface AgentdExitEvent {
  code: number | null;
}

export interface CompanionMovedEvent {
  x: number;
  y: number;
}

/**
 * The point of the companion window that stays where it is as the window
 * changes size: the middle of its bottom edge, where the pet stands, or a
 * bottom corner, so a card beside her grows the window away from her. A
 * video companion names it, and is never pushed down by the screen's top
 * (she has chosen where her labels go by the room around her,
 * `companionAside.ts`); a frame companion names none, and its window keeps
 * its top on its screen.
 */
export type CompanionAnchor = "bottom" | "bottom-left" | "bottom-right";
export const COMPANION_ANCHORS: readonly CompanionAnchor[] = ["bottom", "bottom-left", "bottom-right"];

/** Where the companion stands, and the area of its screen it may move in. */
export interface CompanionPlace {
  x: number;
  y: number;
  width: number;
  height: number;
  area: { x: number; y: number; width: number; height: number };
}

/**
 * A file dropped on the companion, read there for the composer of a
 * conversation: never sent by itself.
 */
export interface CompanionDroppedFile {
  name: string;
  type: string;
  lastModified: number;
  bytes: Uint8Array;
}

/** What the companion may hand the workbench at once: the composer's own limits. */
export const COMPANION_DROP_LIMITS = { files: 8, bytes: 8 * 1024 * 1024 } as const;
/** The longest reply the companion's card takes. */
export const COMPANION_REPLY_LIMIT = 4000;

/** The companion window's size for a frame companion, which never asks for another. */
export const COMPANION_WINDOW = { width: 248, height: 360 } as const;

/** The sizes a companion may ask its window for, inclusive: a video companion at the largest size setting, with her labels and her card beside her, fits. */
export const COMPANION_WINDOW_LIMITS = { width: [220, 640], height: [280, 960] } as const;

/** Every command a surface may ask its host to perform, and what it carries. */
export interface DesktopCommands {
  phoneGetStatus: { payload: Record<string, never>; result: PhoneLocalStatus };
  phoneConfigure: { payload: Partial<PhoneConfiguration>; result: PhoneLocalStatus };
  phonePrepareFcmSender: { payload: Record<string, never>; result: PhoneFcmImport | null };
  phoneConfirmFcmSender: { payload: { importId: string }; result: PhoneLocalStatus };
  phoneCancelFcmSender: { payload: { importId: string }; result: { cancelled: true } };
  phoneRemoveFcmSender: { payload: Record<string, never>; result: PhoneLocalStatus };
  phoneCreatePairingCode: { payload: Record<string, never>; result: PhonePairingCode };
  phoneCancelPairingCode: { payload: Record<string, never>; result: { cancelled: boolean } };
  phoneRevokeDevice: { payload: { deviceId: string }; result: PhoneLocalStatus };
  phoneGetPendingRequests: { payload: Record<string, never>; result: { connectionId: string | null; requests: PhoneDesktopRequest[] } };
  phonePublishWorkflows: { payload: { runs: PhoneWorkflowSummary[] }; result: { workflowRevision: number } };
  phoneCompleteWorkflowStop: { payload: { requestId: string; accepted: boolean; error?: string }; result: { recorded: boolean } };
  phoneCheckTailscale: { payload: Record<string, never>; result: PhoneLocalStatus };
  phoneSetUpTailscale: { payload: Record<string, never>; result: PhoneLocalStatus };
  phoneCancelTailscaleSetup: { payload: Record<string, never>; result: { cancelled: boolean } };
  phoneSetUpRelay: { payload: { url: string; claim?: string }; result: PhoneLocalStatus };
  phoneRemoveRelay: { payload: Record<string, never>; result: PhoneLocalStatus };
  connectAgentd: { payload: ConnectAgentdRequest; result: AgentdInitializeResponse };
  disconnectAgentd: { payload: undefined; result: void };
  callAgentd: { payload: CallAgentdRequest; result: unknown };
  respondAgentdRequest: { payload: RespondAgentdRequest; result: void };
  /** `environment`: with both services running, the side the folder is for
   * (a folder inside WSL is WSL's whichever is asked). */
  /** `asIs`, with Windows: a folder inside WSL stays a Windows one (the New project card's This computer). */
  pickWorkspacePath: { payload: { distro?: string; environment?: AgentEnvironment; asIs?: boolean }; result: string | null };
  /** A folder another desktop app recorded (a Windows path), in the Agents'
   * namespace, converted as the picker converts; or why it cannot be. */
  agentWorkspacePath: { payload: { path: string; environment?: AgentEnvironment }; result: { ok: true; path: string } | { ok: false; message: string } };
  /** Text saved where the person chooses in the system's Save dialog (a conversation's export); the path, or null when cancelled. */
  saveTextFile: { payload: { defaultName: string; text: string }; result: string | null };
  /** Claude Code's `/insights` report for a conversation, opened in the person's browser; false where none is written yet. */
  openClaudeInsightsReport: { payload: { sessionId: string }; result: { opened: boolean } };
  /** The services this desktop runs, and how each is. */
  agentdServices: { payload: undefined; result: AgentdServices };
  /** Starts the side not in front again (the connection drawer). */
  connectAgentdService: { payload: { side: AgentEnvironment }; result: AgentdServices };
  probeWslHost: { payload: ProbeWslHostRequest; result: WslHostStatus };
  installEmbeddedAgentd: { payload: ProbeWslHostRequest; result: WslHostStatus };
  /** Starts Windows' installer for WSL, or for a distribution where WSL is
   * there without one, in a window of its own; it is not waited for. */
  installWsl: { payload: { kind: "wsl" | "distribution" }; result: { started: boolean; detail?: string } };
  /** Where the Agents run, and whether there is a choice. */
  agentEnvironment: { payload: undefined; result: AgentEnvironmentSetting };
  /** Saves where the Agents run; the next connection starts there. */
  setAgentEnvironment: { payload: { environment: AgentEnvironmentChoice }; result: AgentEnvironmentSetting };
  /** The colours of the buttons Windows draws over the page's top corner, as
   * the theme in use has them; says whether the window has such buttons. */
  setWindowChrome: { payload: { color: string; symbolColor: string; remember?: boolean }; result: { overlay: boolean } };
  publishMachineStatus: { payload: MachineStatus; result: void };
  getMachineStatus: { payload: undefined; result: MachineStatus };
  setCompanionVisible: { payload: { visible: boolean }; result: void };
  /** The computer account's name, the profile's name until one is set. */
  systemUserName: { payload: undefined; result: string | null };
  /** Whether this desktop can offer the Windows tool, and whether it does. */
  windowsTool: { payload: undefined; result: WindowsToolSetting };
  setWindowsTool: { payload: { enabled: boolean }; result: WindowsToolSetting };
  /** Antigravity's browser subagent's browser: whether there is one, and its window. */
  agentBrowser: { payload: undefined; result: AgentBrowserSetting };
  setAgentBrowser: { payload: { visible: boolean }; result: AgentBrowserSetting };
  /** Whether minimizing hides the workbench in the notification area. */
  windowBehavior: { payload: undefined; result: WindowBehaviorSetting };
  /** The switch, and the icon's menu words in the reader's language. */
  setWindowBehavior: { payload: { closeToTray?: boolean; trayLabels?: { open: string; quit: string }; editLabels?: EditMenuWords }; result: WindowBehaviorSetting };
  /** Other homes whose Agents' records count on the usage page, in the
   * Agents' namespace: the Windows user's, for a desktop over WSL. */
  usageHomes: { payload: undefined; result: string[] };
  companionOpenSession: { payload: { sessionId: string }; result: void };
  /** Places the companion window where the pet's drag `drag` has taken it:
   * the window's place when that drag began, plus the pointer's distance. */
  companionDrag: { payload: { drag: number; dx: number; dy: number }; result: void };
  /** The pet's own menu at the pointer, in the reader's words: back to the
   * workbench, or close the companion (`companion-closed` follows). */
  companionMenu: { payload: { open: string; close: string }; result: void };
  /** Sizes the companion window to what its pet takes, within
   * `COMPANION_WINDOW_LIMITS`, keeping its `anchor` where it is (the middle
   * of its bottom edge, where the pet stands, when none is named). */
  companionLayout: { payload: { width: number; height: number; anchor?: CompanionAnchor }; result: void };
  /** Lets clicks through the companion window (`through`), still forwarding
   * the pointer's moves to it, or takes them back; Windows and macOS only. */
  companionPointerThrough: { payload: { through: boolean }; result: void };
  /** Brings the workbench forward, as the pet's menu does: a double click on the pet. */
  companionShowWorkbench: { payload: undefined; result: void };
  /** Seconds since the person last used the keyboard or pointer, for the pet to doze. */
  systemIdleSeconds: { payload: undefined; result: number };
  /** Moves the companion by a distance within its screen's work area, for
   * its walks and throws; where it stands now, or null where it may not move. */
  companionNudge: { payload: { dx: number; dy: number }; result: CompanionPlace | null };
  /** Where the companion stands and its screen's work area, moving nothing
   * (a nudge of nothing brings it back within its screen); null off every
   * screen. Read for what goes beside her (`companionAside.ts`). */
  companionPlace: { payload: undefined; result: CompanionPlace | null };
  /** Words for a conversation the companion shows. The host passes them to
   * the workbench, which sends them, or queues them behind a turn at work. */
  companionReply: { payload: { sessionId: string; text: string }; result: void };
  /** An option of an approval the companion shows as simple. The host passes
   * it to the workbench, which answers the approval if it still waits. */
  companionAnswerApproval: { payload: { sessionId: string; approvalId: string; optionId: string }; result: void };
  /** Files dropped on the companion, for the composer of the conversation in
   * view, or of `sessionId` when none is. The workbench comes forward. */
  companionDropFiles: { payload: { sessionId?: string; files: CompanionDroppedFile[] }; result: void };
  webAppList: { payload: undefined; result: WebAppState[] };
  webAppSetBounds: { payload: { app: WebAppId; bounds: PaneRect | null }; result: WebAppState };
  webAppNavigate: { payload: { app: WebAppId; action: "back" | "forward" | "reload" }; result: WebAppState };
  webAppOpenExternal: { payload: { app: WebAppId }; result: void };
  webAppClose: { payload: { app: WebAppId }; result: void };
  webPageList: { payload: undefined; result: WebPageState[] };
  webPageOpen: { payload: { url: string }; result: WebPageState };
  webPageSetBounds: { payload: { page: string; bounds: PaneRect | null }; result: WebPageState };
  webPageLoad: { payload: { page: string; url: string }; result: WebPageState };
  webPageNavigate: { payload: { page: string; action: "back" | "forward" | "reload" | "stop" }; result: WebPageState };
  webPageOpenExternal: { payload: { page: string }; result: void };
  webPageClose: { payload: { page: string }; result: void };
  webPageFind: { payload: { page: string; text: string; forward?: boolean; findNext?: boolean }; result: void };
  webPageStopFind: { payload: { page: string }; result: void };
  webPageZoom: { payload: { page: string; action: "in" | "out" | "reset" }; result: WebPageState };
  webPagesClearData: { payload: undefined; result: void };
  webPageShare: { payload: { page: string; sessionId: string }; result: BrowserPageState };
  webPagePick: { payload: { page: string }; result: WebPagePicked | null };
  webPageStopPick: { payload: { page: string }; result: void };
  webPageUnshare: { payload: { page: string }; result: void };
  webDownloadList: { payload: undefined; result: WebDownload[] };
  webDownloadCancel: { payload: { id: string }; result: void };
  webDownloadShow: { payload: { id: string }; result: void };
  webDownloadsClear: { payload: undefined; result: void };
  webHistoryList: { payload: { query?: string; limit?: number }; result: WebHistoryEntry[] };
  webHistoryClear: { payload: undefined; result: void };
  /** One visit (`visitedAtMs`) or every visit of an address leaves the history. */
  webHistoryRemove: { payload: { url: string; visitedAtMs?: number }; result: void };
  /** A site's own icon for a bookmark or a recent page, as a data URL; null where it has none. */
  webFavicon: { payload: { url: string }; result: string | null };
  webBrowserSettings: { payload: undefined; result: WebBrowserSettings };
  companionPackStatus: { payload: { pet: string }; result: CompanionPackStatus };
  /** Fetches the set where it is not here yet; at once where it is. */
  companionPackDownload: { payload: { pet: string }; result: CompanionPackStatus };
  companionPackCancel: { payload: { pet: string }; result: CompanionPackStatus };
  /** Deletes a downloaded set from this computer. */
  companionPackRemove: { payload: { pet: string }; result: CompanionPackStatus };
  setWebBrowserSettings: { payload: Partial<WebBrowserSettings>; result: WebBrowserSettings };
  browserOpen: { payload: { sessionId: string; url: string }; result: BrowserPageState };
  browserList: { payload: undefined; result: BrowserPageState[] };
  browserClose: { payload: { browserId: string }; result: void };
  browserSetBounds: { payload: { browserId: string; bounds: PaneRect | null }; result: BrowserPageState };
  browserNavigate: { payload: { browserId: string; url: string }; result: BrowserPageState };
  browserInspect: { payload: { browserId: string }; result: BrowserSnapshot };
  browserClick: { payload: { browserId: string; ref: string }; result: BrowserActionResult };
  browserType: { payload: { browserId: string; ref: string; text: string }; result: BrowserActionResult };
  browserScreenshot: { payload: { browserId: string }; result: BrowserShot };
  browserSetOwner: { payload: { browserId: string; owner: BrowserOwner }; result: BrowserPageState };
  browserStop: { payload: { browserId: string }; result: BrowserPageState };
}

export type DesktopCommand = keyof DesktopCommands;
export type DesktopCommandPayload<C extends DesktopCommand> = DesktopCommands[C]["payload"];
export type DesktopCommandResult<C extends DesktopCommand> = DesktopCommands[C]["result"];

/** Every event a host may push at a surface, and what it carries. */
export interface DesktopEvents {
  "phone-status": PhoneLocalStatus;
  "phone-workflow-stop": PhoneWorkflowStop;
  /** A paired phone renamed, favoured, archived or deleted a conversation. */
  "phone-sessions-changed": { sessionId: string; deleted: boolean };
  "agentd-request": AgentdRequestEvent;
  "agentd-notification": AgentdNotificationEvent;
  "agentd-exit": AgentdExitEvent;
  "agentd-stderr": string;
  /** A service started, ended or came to the front. */
  "agentd-services": AgentdServices;
  "machine-status": MachineStatus;
  "companion-open-session": string;
  "companion-reply": { sessionId: string; text: string };
  "companion-answer-approval": { sessionId: string; approvalId: string; optionId: string };
  "companion-drop-files": { sessionId?: string; files: CompanionDroppedFile[] };
  "companion-moved": CompanionMovedEvent;
  /** The user closed the companion from its own menu. */
  "companion-closed": null;
  /** A companion's set arrived, moved on its way, failed or went. */
  "companion-pack": CompanionPackStatus;
  "web-app-state": WebAppState;
  "web-page-state": WebPageState;
  "web-page-opened": WebPageOpenedEvent;
  "web-page-found": WebPageFound;
  "web-page-key": WebPageKey;
  "web-download": WebDownload;
  /** A panel shortcut pressed while a page drawn in the panel had the keyboard. */
  "panel-shortcut": PanelShortcut;
  "browser-state": BrowserPageState;
  "browser-requested": { sessionId: string };
}

export type DesktopEvent = keyof DesktopEvents;
export type DesktopEventPayload<E extends DesktopEvent> = DesktopEvents[E];

/** The Windows tool as the host offers it: only a Windows desktop can. */
export interface WindowsToolSetting {
  available: boolean;
  enabled: boolean;
}

/**
 * The browser the desktop starts for Antigravity's browser subagent: there
 * is one when an Edge or Chrome was found; headless unless `visible`.
 */
export interface AgentBrowserSetting {
  available: boolean;
  visible: boolean;
}

/**
 * Whether closing the window leaves Synchord running behind its icon in the
 * notification area, which only a Windows desktop offers.
 */
/** The right-click menu's words for the workbench's own text, in the reader's language. */
export interface EditMenuWords {
  undo: string;
  redo: string;
  cut: string;
  copy: string;
  paste: string;
  delete: string;
  selectAll: string;
  copyLink: string;
}

export interface WindowBehaviorSetting {
  available: boolean;
  closeToTray: boolean;
}

/**
 * The command and event names, as values.
 *
 * The preload validates against these before touching IPC, so a compromised or
 * merely buggy renderer cannot invoke a channel the contract does not name.
 * They are derived from the same declarations the types come from: a command
 * added above without a name here does not compile.
 */
export const DESKTOP_COMMANDS = [
  ...PHONE_LOCAL_COMMANDS,
  "connectAgentd",
  "disconnectAgentd",
  "callAgentd",
  "respondAgentdRequest",
  "pickWorkspacePath",
  "agentWorkspacePath",
  "saveTextFile",
  "openClaudeInsightsReport",
  "agentdServices",
  "connectAgentdService",
  "probeWslHost",
  "installEmbeddedAgentd",
  "installWsl",
  "agentEnvironment",
  "setAgentEnvironment",
  "setWindowChrome",
  "publishMachineStatus",
  "getMachineStatus",
  "setCompanionVisible",
  "systemUserName",
  "windowsTool",
  "setWindowsTool",
  "agentBrowser",
  "setAgentBrowser",
  "windowBehavior",
  "setWindowBehavior",
  "usageHomes",
  "companionOpenSession",
  "companionDrag",
  "companionMenu",
  "companionLayout",
  "companionPointerThrough",
  "companionShowWorkbench",
  "systemIdleSeconds",
  "companionNudge",
  "companionPlace",
  "companionReply",
  "companionAnswerApproval",
  "companionDropFiles",
  "webAppList",
  "webAppSetBounds",
  "webAppNavigate",
  "webAppOpenExternal",
  "webAppClose",
  "webPageList",
  "webPageOpen",
  "webPageSetBounds",
  "webPageLoad",
  "webPageNavigate",
  "webPageOpenExternal",
  "webPageClose",
  "webPageFind",
  "webPageStopFind",
  "webPageZoom",
  "webPagesClearData",
  "webPageShare",
  "webPageUnshare",
  "webPagePick",
  "webPageStopPick",
  "webDownloadList",
  "webDownloadCancel",
  "webDownloadShow",
  "webDownloadsClear",
  "webHistoryList",
  "webHistoryClear",
  "webHistoryRemove",
  "webFavicon",
  "webBrowserSettings",
  "setWebBrowserSettings",
  "companionPackStatus",
  "companionPackDownload",
  "companionPackCancel",
  "companionPackRemove",
  "browserOpen",
  "browserList",
  "browserClose",
  "browserSetBounds",
  "browserNavigate",
  "browserInspect",
  "browserClick",
  "browserType",
  "browserScreenshot",
  "browserSetOwner",
  "browserStop",
] as const satisfies readonly DesktopCommand[];

export const DESKTOP_EVENTS = [
  "phone-workflow-stop",
  "phone-sessions-changed",
  "phone-status",
  "agentd-request",
  "agentd-notification",
  "agentd-exit",
  "agentd-stderr",
  "agentd-services",
  "machine-status",
  "companion-open-session",
  "companion-reply",
  "companion-answer-approval",
  "companion-drop-files",
  "companion-moved",
  "companion-closed",
  "companion-pack",
  "web-app-state",
  "web-page-state",
  "web-page-opened",
  "web-page-found",
  "web-page-key",
  "web-download",
  "panel-shortcut",
  "browser-state",
  "browser-requested",
] as const satisfies readonly DesktopEvent[];

/**
 * Which commands and events each surface is allowed to use.
 *
 * The workbench is the only window that owns sessions, so it is the only one
 * that may drive or answer `agentd`. The companion reads the status projection
 * the host publishes and asks to navigate; it is never handed a prompt, a
 * message chunk or a reverse approval.
 */
export const SURFACE_COMMANDS: Record<DesktopSurface, readonly DesktopCommand[]> = {
  workbench: [
    ...PHONE_LOCAL_COMMANDS,
    "systemUserName",
    "windowsTool",
    "setWindowsTool",
    "agentBrowser",
    "setAgentBrowser",
    "windowBehavior",
    "setWindowBehavior",
    "usageHomes",
    "connectAgentd",
    "disconnectAgentd",
    "callAgentd",
    "respondAgentdRequest",
    "pickWorkspacePath",
  "agentWorkspacePath",
    "saveTextFile",
    "openClaudeInsightsReport",
    "agentdServices",
    "connectAgentdService",
    "probeWslHost",
    "installEmbeddedAgentd",
    "installWsl",
    "agentEnvironment",
    "setAgentEnvironment",
    "setWindowChrome",
    "publishMachineStatus",
    "getMachineStatus",
    "setCompanionVisible",
    "companionOpenSession",
    "webAppList",
    "webAppSetBounds",
    "webAppNavigate",
    "webAppOpenExternal",
    "webAppClose",
    "webPageList",
    "webPageOpen",
    "webPageSetBounds",
    "webPageLoad",
    "webPageNavigate",
    "webPageOpenExternal",
    "webPageClose",
    "webPageFind",
    "webPageStopFind",
    "webPageZoom",
    "webPagesClearData",
    "webPageShare",
    "webPageUnshare",
    "webPagePick",
    "webPageStopPick",
    "webDownloadList",
    "webDownloadCancel",
    "webDownloadShow",
    "webDownloadsClear",
    "webHistoryList",
    "webHistoryClear",
    "webHistoryRemove",
    "webFavicon",
    "webBrowserSettings",
    "setWebBrowserSettings",
    "companionPackStatus",
    "companionPackDownload",
    "companionPackCancel",
    "companionPackRemove",
    "browserOpen",
    "browserList",
    "browserClose",
    "browserSetBounds",
    "browserNavigate",
    "browserInspect",
    "browserClick",
    "browserType",
    "browserScreenshot",
    "browserSetOwner",
    "browserStop",
  ],
  companion: ["getMachineStatus", "companionPackStatus", "companionOpenSession", "companionDrag", "companionMenu", "companionLayout", "companionPointerThrough", "companionShowWorkbench", "systemIdleSeconds", "companionNudge", "companionPlace", "companionReply", "companionAnswerApproval", "companionDropFiles"],
};

export const SURFACE_EVENTS: Record<DesktopSurface, readonly DesktopEvent[]> = {
  workbench: ["phone-workflow-stop", "phone-sessions-changed", "phone-status", "agentd-request", "agentd-notification", "agentd-exit", "agentd-stderr", "agentd-services", "companion-open-session", "companion-reply", "companion-answer-approval", "companion-drop-files", "companion-closed", "companion-pack", "browser-state", "browser-requested", "web-app-state", "web-page-state", "web-page-opened", "web-page-found", "web-page-key", "web-download", "panel-shortcut"],
  companion: ["machine-status", "companion-moved", "companion-pack"],
};

/**
 * A host that does not implement this action, said plainly.
 *
 * Callers that can carry on without the action catch this; callers that cannot
 * show it. Either way the workbench never reports an action as done because the
 * host silently returned `undefined`.
 */
export class DesktopHostUnavailable extends Error {
  readonly command: DesktopCommand;
  readonly hostKind: DesktopHostKind;

  constructor(command: DesktopCommand, hostKind: DesktopHostKind) {
    super(
      hostKind === "absent"
        ? `${command} needs the Synchord desktop host, which is not running this page.`
        : `${command} is not implemented by the ${hostKind} desktop host yet.`,
    );
    this.name = "DesktopHostUnavailable";
    this.command = command;
    this.hostKind = hostKind;
  }
}

/** What the Electron preload exposes on `window.synchord`. */
export interface DesktopHostBridge {
  readonly host: "electron";
  readonly surface: DesktopSurface;
  readonly contractVersion: number;
  invoke(command: string, payload: unknown): Promise<unknown>;
  on(event: string, handler: (payload: unknown) => void): () => void;
}

/**
 * Bumped when a command or event changes shape.
 *
 * The renderer and the preload are built together, but a packaged preview can
 * be launched against a stale `dist`, and the failure to avoid is a workbench
 * that half-works. The host refuses a mismatched bridge instead.
 */
export const DESKTOP_CONTRACT_VERSION = 10;
