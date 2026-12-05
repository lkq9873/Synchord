/**
 * The Synchord desktop host, on Electron.
 *
 * What it owns: the windows, the `agentd` child process, native dialogs, the
 * Windows/WSL boundary and the companion status projection. What it does not
 * own, and must not start owning: sessions, turns, approvals as decisions,
 * workspace files, Git and terminals. Those belong to `agentd`, which is
 * unchanged and platform-neutral, and to the React workbench, which is the
 * same application it was under Tauri.
 *
 * Three rules shape the file:
 *
 * - **Renderers are sandboxed and isolated.** No Node in a page, no remote
 *   module, and a `contextBridge` surface that is a fixed list of commands
 *   rather than a general `invoke`.
 * - **A window's surface is assigned here**, never claimed by the page. The
 *   workbench is the only window that may drive `agentd`.
 * - **The application's own pages are served from a real origin.** A custom
 *   standard scheme, not `file://`, because settings, layout, avatars and
 *   backgrounds live in that origin's storage and `file://` does not reliably
 *   have any.
 */
import { BrowserWindow, Menu, app, clipboard, dialog, ipcMain, nativeImage, nativeTheme, net, powerMonitor, protocol, safeStorage, session, shell, type WebContents } from "electron";
import { spawn } from "node:child_process";
import { existsSync, statSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { userInfo } from "node:os";
import { join, resolve, win32 } from "node:path";
import { pathToFileURL } from "node:url";

import {
  COMPANION_ANCHORS,
  COMPANION_WINDOW_LIMITS,
  type CompanionAnchor,
  DESKTOP_CONTRACT_VERSION,
  SURFACE_COMMANDS,
  type AgentEnvironment,
  type AgentEnvironmentSetting,
  type DesktopCommand,
  type DesktopEvent,
  type DesktopSurface,
} from "../src/desktopHostContract";
import { sanitizeMachineStatus, type MachineStatus } from "../src/machineStatus";
import { companionAnswer, companionDrop, companionReply } from "./host/companionRequests";
import { AgentdBridge, AgentdRpcError, ConnectFailureError, type HostRequests } from "./host/agentdBridge";
import { ServiceHub, hubSideName, type ServiceSide } from "./host/serviceHub";
import { HOST_COMMAND_CHANNEL, HOST_EVENT_CHANNEL, type HostCommandRequest, type HostResult } from "./host/channels";
import { setServiceHome, setWindowsService } from "./host/agentdCommand";
import { exportFileName } from "./host/exportFile";
import { resolveAcceptance, resolveIdentity } from "./host/previewConfig";
import { spawnAgentdService } from "./host/serviceProcess";
import { prewarmBundledAgentd, resolveAgentdPath, resolveWindowsService, windowsServiceFailure } from "./host/serviceSelection";
import { BUNDLED_AGENTD_PATH } from "../src/serviceSelection";
import { startWslInstall } from "./host/wslInstall";
import { chromeColors, firstChromeColors, TITLE_BAR_HEIGHT, windowChromeOptions } from "./host/windowChrome";
import { defaultWslDistro, installEmbeddedAgentd, probeHost, wslHomeForWindows, type EmbeddedService } from "./host/wslProbe";
import { normalizeDistro, encodeConnectFailure, connectFailure } from "./host/wslText";
import { pickerDistro, windowsServiceWorkspacePath, windowsWorkspaceToAgentPath, workspaceToAgentPath } from "./host/workspacePath";
import { hostPathOfAgentPath, isClaudeInsightsReport } from "./host/agentReport";
import { agentPathForForeignWorkspace, codexDesktopLocations } from "./host/codexDesktopStore";
import { antigravityDesktopLocations } from "./host/antigravityDesktopStore";
import { claudeDesktopListFolder, claudeDesktopListLocations, claudeDesktopLocations } from "./host/claudeDesktopStore";
import { AgentBrowser, findAgentBrowser } from "./host/agentBrowser";
import { BrowserPanes } from "./host/browserPanes";
import { BrowserTools } from "./host/browserTools";
import { DesktopWindows } from "./host/desktopWindows";
import { HostPreferencesStore } from "./host/hostPreferences";
import { TrayPresence, validTrayLabels } from "./host/trayPresence";
import { taskbarIsLight, trayIconName } from "./host/taskbarTheme";
import { DEFAULT_EDIT_MENU_LABELS, editMenuTemplate, validEditMenuLabels, type EditMenuLabels } from "./host/editMenu";
import { rendererFile } from "./host/rendererPath";
import { WindowsHelper } from "./host/windowsHelper";
import { WindowsTools } from "./host/windowsTools";
import { WebApps } from "./host/webApps";
import { WebHistory } from "./host/webHistory";
import { WebFavicons } from "./host/webFavicons";
import { WEB_PAGE_PARTITION, WebPages } from "./host/webPages";
import { WebBrowserSettingsStore } from "./host/webBrowserSettings";
import { CompanionPackStore } from "./host/companionPacks";
import { WebDownloads } from "./host/webDownloads";
import { isSurfaceUrl, linkDestination } from "./host/surfacePolicy";
import { PhoneGateway } from "./host/phone/gateway";
import { isPhoneCommand, phoneCommand } from "./host/phone/commands";
import { findTailscale, tailscaleExec } from "./host/phone/tailscale";

const SCHEME = "synchord";
const WORKBENCH_ORIGIN = `${SCHEME}://workbench`;
const DEV_SERVER = process.env.SYNCHORD_DEV_SERVER;

/**
 * Where the built renderer and the carried resources are.
 *
 * The renderer ships beside the host in the application directory, packaged or
 * not, so one path works in both layouts. The Linux service does not: it is a
 * resource outside the application, where it can be hashed, replaced and piped
 * into WSL as an ordinary file.
 */
const rendererRoot = resolve(app.getAppPath(), "dist");
const resourcesRoot = app.isPackaged ? process.resourcesPath : resolve(app.getAppPath(), "electron/resources");

const identity = resolveIdentity(resourcesRoot, process.env);
app.setName(identity.name);
if (process.platform === "win32") app.setAppUserModelId(identity.id);
// Before `ready`, and before anything has read a path: a preview that shares
// the installed application's state directory is not a preview.
app.setPath("userData", identity.userDataDir ?? join(app.getPath("appData"), identity.id));
// A preview an agent drives without anyone's screen (`resolveAcceptance`).
// Before `ready`: the switches are read once, when Chromium starts.
const acceptance = resolveAcceptance(identity, process.env);
if (acceptance) {
  app.commandLine.appendSwitch("remote-debugging-port", String(acceptance.port));
  app.commandLine.appendSwitch("remote-debugging-address", "127.0.0.1");
  // A window off every screen is still drawn.
  app.commandLine.appendSwitch("disable-features", "CalculateNativeWinOcclusion");
  // Its service and scripts start in a home of their own on the Agent machine.
  setServiceHome(acceptance.home);
}

const embeddedService = resolveEmbeddedService();
const embeddedWindowsService = resolveEmbeddedWindowsService();
/** Other apps' windows, through UI Automation: only a Windows desktop has them. */
const windowsDesktop = process.platform === "win32";
const preferences = new HostPreferencesStore(join(app.getPath("userData"), "host-preferences.json"));
/** The built-in browser's settings: its links, its cookies, the sites the Agent is always allowed on. */
const webBrowser = new WebBrowserSettingsStore(join(app.getPath("userData"), "web-browser.json"));
/** The companions' sets downloaded when one is chosen, kept here and served on the app's origin. */
const companionPacks = new CompanionPackStore(
  join(app.getPath("userData"), "companion-packs"),
  (url, init) => net.fetch(url, { signal: init.signal }),
  (status) => { sendToSurface("workbench", "companion-pack", status); sendToSurface("companion", "companion-pack", status); },
);
if (windowsDesktop) {
  // The Windows service keeps its state where agentd itself would on
  // Windows, `%LOCALAPPDATA%\Synchord\state`, apart from WSL's; an
  // acceptance run's, under its own Windows home, and one without such a
  // home has no Windows service at all.
  const home = acceptance?.windowsHome;
  const localAppData = home ? win32.join(home, "AppData", "Local") : process.env.LOCALAPPDATA || win32.join(app.getPath("home"), "AppData", "Local");
  if (!acceptance || home) setWindowsService({ stateDir: win32.join(localAppData, "Synchord", "state"), ...(home ? { home } : {}) });
}
/**
 * Where the Agents run now: on a Windows desktop, Windows itself once that
 * is chosen and WSL otherwise (as before there was a choice); nothing to
 * choose anywhere else.
 */
function agentEnvironment(): AgentEnvironment | undefined {
  if (!windowsDesktop) return undefined;
  return preferences.get().agentEnvironment === "windows" ? "windows" : "wsl";
}
function agentEnvironmentSetting(): AgentEnvironmentSetting {
  const saved = preferences.get();
  return {
    available: windowsDesktop,
    ...(windowsDesktop && saved.agentEnvironment ? { chosen: saved.agentEnvironment } : {}),
    windowsService: windowsDesktop && embeddedWindowsService.available,
    ...(windowsDesktop && saved.wslDistro ? { wslDistro: saved.wslDistro } : {}),
  };
}
const windowsToolOn = () => windowsDesktop && preferences.get().windowsTool;
const closeToTrayOn = () => windowsDesktop && preferences.get().closeToTray;
const windowBehavior = () => ({ available: windowsDesktop, closeToTray: closeToTrayOn() });
/** Antigravity's browser subagent's browser: Edge or Chrome in a profile of its own. */
const agentBrowser = new AgentBrowser({
  executable: findAgentBrowser(process.platform, process.env),
  profile: join(app.getPath("userData"), "agent-browser"),
  visible: () => preferences.get().agentBrowserWindow,
});
const agentBrowserSetting = () => ({ available: agentBrowser.available, visible: preferences.get().agentBrowserWindow });
/** What the service is told on connecting; the Windows tool follows its switch. */
const hostCapabilities = { browserToolsV1: true, windowsToolsV1: windowsToolOn(), agentBrowserV1: agentBrowser.available };
const hostRequests: HostRequests = {
  methods: new Set(["browser.prepare", "browser.execute", "browser.allow", "agentBrowser.ensure", ...(windowsDesktop ? ["windows.prepare", "windows.execute"] : [])]),
  capabilities: hostCapabilities,
  // Antigravity's browser is held by each service that asked for it, WSL's
  // and Windows' apart: one going idle releases only its own hold.
  request: (method, params, signal, service) => method === "agentBrowser.ensure"
    ? agentBrowser.ensure(service)
    : method.startsWith("windows.")
      ? windowsTools.request(method, params, signal)
      : browserTools.request(method, params, signal),
  notification: (method, params, signal, service) => {
    if (method === "browser.cancel") browserTools.cancel(params, signal);
    if (method === "windows.cancel") windowsTools.cancel(params, signal);
    if (method === "agentBrowser.release") agentBrowser.release(service);
  },
};
/**
 * Both services at once on a Windows desktop whose build carries the Windows
 * one: WSL's and Windows' own, each project
 * running in its own; elsewhere the one local service.
 */
// An acceptance run has a Windows service only where it was given a Windows
// home of its own (phase 1's rule): without one, it runs WSL's alone.
const dualServices = windowsDesktop && embeddedWindowsService.available && (!acceptance || Boolean(acceptance.windowsHome));
const hub = new ServiceHub(windowsDesktop
  ? { wsl: new AgentdBridge(spawnAgentdService, hostRequests), ...(dualServices ? { windows: new AgentdBridge(spawnAgentdService, hostRequests) } : {}) }
  : { local: new AgentdBridge(spawnAgentdService, hostRequests) }, primarySide());
/** The side asked for what has no owner of its own: the one chosen for where Agents run. */
function primarySide(): ServiceSide {
  if (!windowsDesktop) return "local";
  return agentEnvironment() === "windows" && dualServices ? "windows" : "wsl";
}
/** What the last connection asked of WSL: its distribution and service, for a WSL started beside Windows. */
let wslRequest: { distro?: string; agentdPath: string } | undefined;
let phone: PhoneGateway | undefined;
const surfaces = new Map<number, DesktopSurface>();
let machineStatus: MachineStatus = { connection: "disconnected", liveCount: 0, pendingApprovals: 0, sessions: [] };
/** The WSL distro the running service was started in, named or WSL's default then. */
let serviceDistro: string | undefined;
/** Where the running service runs, Windows or WSL, on a Windows desktop. */
let serviceEnvironment: AgentEnvironment | undefined;
/** The running service's environment, or the chosen one while none runs. */
function currentEnvironment(): AgentEnvironment | undefined {
  if (dualServices) return hub.primary === "windows" ? "windows" : "wsl";
  return hub.connected(hub.primary) && serviceEnvironment ? serviceEnvironment : agentEnvironment();
}
let workbench: BrowserWindow | undefined;
let serviceStopped = false;
let stopping: Promise<void> | undefined;
let quitScheduled = false;
/**
 * The pages' cookies, forgotten as Synchord starts where they are kept only
 * until it quits -- a quit that never finished left them -- before any page
 * opens.
 */
let pagesReady: Promise<unknown> = Promise.resolve();
const forgetPageCookies = () => session.fromPartition(WEB_PAGE_PARTITION).clearStorageData({ storages: ["cookies"] }).catch(() => undefined);

/** The Windows service this build carries, beside the Linux one. */
function resolveEmbeddedWindowsService(): EmbeddedService {
  if (process.platform !== "win32") return { path: undefined, available: false, desktopVersion: app.getVersion() };
  const candidates = [process.env.SYNCHORD_EMBEDDED_AGENTD_EXE, join(resourcesRoot, "agentd.exe")].filter((value): value is string => Boolean(value));
  for (const candidate of candidates) {
    try {
      if (statSync(candidate).isFile()) return { path: candidate, available: true, desktopVersion: app.getVersion() };
    } catch {
      // A build without the Windows service runs the Agents in WSL only.
    }
  }
  return { path: undefined, available: false, desktopVersion: app.getVersion() };
}

function resolveEmbeddedService(): EmbeddedService {
  const explicit = process.env.SYNCHORD_EMBEDDED_AGENTD;
  const candidates = [explicit, join(resourcesRoot, "agentd-linux")].filter((value): value is string => Boolean(value));
  for (const candidate of candidates) {
    try {
      if (statSync(candidate).isFile()) {
        return { path: candidate, available: true, desktopVersion: app.getVersion() };
      }
    } catch {
      // A build without a carried service is normal; Settings simply cannot offer to install one.
    }
  }
  return { path: undefined, available: false, desktopVersion: app.getVersion() };
}

protocol.registerSchemesAsPrivileged([
  {
    scheme: SCHEME,
    privileges: { standard: true, secure: true, supportFetchAPI: true, stream: true, codeCache: true },
  },
]);

/**
 * Serve the built workbench from `synchord://workbench/...`.
 *
 * Everything is resolved under the renderer root and refused if it escapes,
 * because this handler answers whatever a page asks for and a page is the one
 * part of the system an attacker could reach first.
 */
function registerRendererProtocol(): void {
  protocol.handle(SCHEME, async (request) => {
    const url = new URL(request.url);
    if (url.host !== "workbench") return new Response("Not found", { status: 404 });
    // A downloaded companion's file: only of a whole set, as the catalogue names it.
    if (url.pathname.startsWith("/companion-packs/")) {
      const [pet = "", revision = "", name = "", ...rest] = url.pathname.slice("/companion-packs/".length).split("/");
      const file = rest.length === 0 ? companionPacks.file(pet, revision, decodeURIComponent(name)) : undefined;
      return file ? net.fetch(pathToFileURL(file).toString()) : new Response("Not found", { status: 404 });
    }
    const named = rendererFile(rendererRoot, url.pathname);
    if ("status" in named) return new Response(named.status === 400 ? "Invalid path" : "Forbidden", { status: named.status });
    const target = named.file;
    if (!existsSync(target)) return new Response("Not found", { status: 404 });
    const response = await net.fetch(pathToFileURL(target).toString());
    if (!target.endsWith(".html")) return response;
    const headers = new Headers(response.headers);
    // `frame-src blob:` is the Files panel's PDF, framed from bytes the
    // page itself turned into a blob; nothing else is framed.
    headers.set("Content-Security-Policy", "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; worker-src 'self' blob:; frame-src blob:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'");
    return new Response(response.body, { status: response.status, headers });
  });
}

function pageUrl(page: string): string {
  return DEV_SERVER ? new URL(page, DEV_SERVER).toString() : `${WORKBENCH_ORIGIN}/${page}`;
}

function preloadFor(surface: DesktopSurface): string {
  return join(app.getAppPath(), "dist-electron", `preload.${surface}.cjs`);
}

/** What the taskbar and the window frame say this Synchord is. */
const windowTitle = identity.titleSuffix ? `Synchord — ${identity.titleSuffix}` : "Synchord";
const desktopWindows = new DesktopWindows({
  pageUrl, preloadFor, surfaces, send: sendToSurface, workbench: () => workbench,
  title: windowTitle, devServer: DEV_SERVER, offscreen: acceptance !== undefined,
  // Electron forwards no pointer moves to a window that lets clicks through
  // on Linux, so there the companion keeps them.
  pointerThrough: process.platform !== "linux",
});

/**
 * The AI vendors' web apps, as tabs of the workbench's panel. Drawn and
 * hidden by the workbench like the embedded browser; no Agent tool reaches
 * them.
 */
const webApps = new WebApps({
  workbench: () => workbench,
  send: (event, payload) => void sendToSurface("workbench", event, payload),
  shortcut: (action) => void sendToSurface("workbench", "panel-shortcut", action),
  openExternal: (url) => void shell.openExternal(url),
});

/** Where the user's own pages went, on this computer only. */
const webHistory = new WebHistory(join(app.getPath("userData"), "web-history.json"));

/** Sites' own icons for the new tab, fetched through the pages' own session and kept here. */
const webFavicons = new WebFavicons(join(app.getPath("userData"), "web-favicons.json"),
  (url, init) => session.fromPartition(WEB_PAGE_PARTITION).fetch(url, { signal: init.signal, credentials: "omit" }));

/** What the user's pages download, into the Downloads folder. */
const webDownloads = new WebDownloads({
  folder: () => app.getPath("downloads"),
  send: (event, payload) => void sendToSurface("workbench", event, payload),
  showItemInFolder: (path) => shell.showItemInFolder(path),
});

/** The user's own web pages, tabs of the panel beside the web apps. */
const webPages = new WebPages({
  workbench: () => workbench,
  send: (event, payload) => void sendToSurface("workbench", event, payload),
  opened: (payload) => void sendToSurface("workbench", "web-page-opened", payload),
  found: (payload) => void sendToSurface("workbench", "web-page-found", payload),
  pageKey: (payload) => void sendToSurface("workbench", "web-page-key", payload),
  closed: (page) => browserPanes.unshare(page),
  visited: (url, title) => webHistory.visited(url, title),
  retitled: (url, title) => webHistory.retitled(url, title),
  iconsDeclared: (url, icons) => webFavicons.declared(url, icons),
  shortcut: (action) => void sendToSurface("workbench", "panel-shortcut", action),
  openExternal: (url) => void shell.openExternal(url),
});

/**
 * The embedded browser the user and an Agent share.
 *
 * It draws inside the workbench window, above the renderer's own document, and
 * is positioned by the workbench -- which is also how it is hidden: a pane with
 * no rectangle is not visible, and that is what keeps an approval dialog from
 * appearing behind the page it is asking about.
 */
const browserPanes = new BrowserPanes({
  workbench: () => workbench,
  send: (event, payload) => sendToSurface("workbench", event, payload),
  shortcut: (action) => void sendToSurface("workbench", "panel-shortcut", action),
});
const browserTools = new BrowserTools(browserPanes, (sessionId) => {
  sendToSurface("workbench", "browser-requested", { sessionId });
}, webBrowser);
// Windows PowerShell by its full path, never whichever `powershell` a PATH
// finds first.
const windowsHelper = new WindowsHelper(() => spawn(
  join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe"),
  ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", join(resourcesRoot, "windows-ui.ps1")],
  { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] },
));
// Synchord's own windows are never the tool's: the host's and every process
// Electron started for it.
const windowsTools = new WindowsTools(windowsHelper, () => [process.pid, ...app.getAppMetrics().map((metric) => metric.pid)], windowsToolOn);

/**
 * The icon is Synchord's own file, which Windows reads at the size its
 * notification area wants (20 px at 125 %; each `tray-on-*.ico` carries it):
 * the glyph alone, white on a dark taskbar and black on a light one
 * (`taskbarTheme.ts`). The shell's icon for the
 * executable came back as Windows' generic one, measured on the installed
 * 1.5.0. Packaged, the files sit beside the other resources
 * (electron-builder.json). Quit closes the window for good, and that is
 * what ends Synchord, so the service stops the same way.
 */
const trayIconDirectory = app.isPackaged ? process.resourcesPath : resolve(app.getAppPath(), "electron/build");
let trayRestyles = false;
/** The right-click menu's words, in the reader's language once the workbench says it. */
let editMenuLabels: EditMenuLabels = DEFAULT_EDIT_MENU_LABELS;
const trayPresence = new TrayPresence({
  // An acceptance run puts nothing in the notification area: closing it ends it.
  enabled: () => !acceptance && closeToTrayOn(),
  title: windowTitle,
  icon: async () => {
    const own = nativeImage.createFromPath(join(trayIconDirectory, trayIconName(await taskbarIsLight())));
    return own.isEmpty() ? app.getFileIcon(process.execPath, { size: "small" }) : own;
  },
  quit: () => {
    if (workbench && !workbench.isDestroyed()) workbench.close();
    else beginQuit();
  },
});

function createWorkbench(): BrowserWindow {
  const chrome = firstChromeColors(preferences.get().windowChrome, nativeTheme.shouldUseDarkColors);
  const window = new BrowserWindow({
    width: 1280,
    height: 760,
    minWidth: 760,
    minHeight: 600,
    // An acceptance run is off every screen and out of the taskbar.
    ...(acceptance ? { x: -32000, y: -32000, skipTaskbar: true } : { center: true }),
    show: false,
    title: windowTitle,
    backgroundColor: chrome.color,
    autoHideMenuBar: true,
    // No strip of its own on Windows: the page reaches the top, and the theme
    // gives the three buttons their colours once it is read (`setWindowChrome`);
    // until then they are the ones it gave last time.
    ...windowChromeOptions(process.platform, chrome),
    webPreferences: {
      preload: preloadFor("workbench"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webviewTag: false,
      spellcheck: false,
      // Chromium's PDF viewer for the Files panel. Electron's only
      // plugin; measured on 44.4.1, without it a framed PDF stays blank.
      plugins: true,
      ...(acceptance ? { backgroundThrottling: false } : {}),
    },
  });
  /**
   * Read the id now, not later.
   *
   * `window.webContents` is gone by the time `closed` fires, and touching it
   * there does not throw a catchable error -- measured on a real build, it
   * wedges the process during teardown, so the app emits `quit`, the window
   * disappears and the executable keeps running with nothing to close. Even
   * `app.exit()` does not end it. Holding the number is the whole fix.
   */
  const contentsId = window.webContents.id;
  surfaces.set(contentsId, "workbench");
  window.once("ready-to-show", () => { if (acceptance) window.showInactive(); else window.show(); });
  trayPresence.attach(window);
  // A right click on the workbench's own text: editing in a field, Copy on a
  // selection, Copy Link on a link (editMenu.ts). Its own menus prevent this.
  window.webContents.on("context-menu", (_event, params) => {
    const template = editMenuTemplate(params, editMenuLabels, (text) => clipboard.writeText(text));
    if (template.length > 0) Menu.buildFromTemplate(template).popup({ window });
  });
  // Windows says a theme changed when either mode does; the taskbar's is read
  // again. Once, however many times the window is made.
  if (!trayRestyles) { trayRestyles = true; nativeTheme.on("updated", () => trayPresence.restyle()); }

  /**
   * The host decides the title, not the page.
   *
   * Electron adopts the document's `<title>` as soon as it loads, which erased
   * the preview suffix and left a preview window that read "Synchord" -- the
   * same as the installed application, in the same taskbar. The two must be
   * told apart at a glance, because they share Agents, credentials and session
   * storage and only one of them should be running.
   */
  window.webContents.on("page-title-updated", (event) => {
    event.preventDefault();
    if (!window.isDestroyed()) window.setTitle(windowTitle);
  });

  // External links -- the Muse billing note, a link a terminal program printed
  // such as an Agent's sign-in URL -- open in the user's browser, and plain
  // http in a page of the panel's own (`linkDestination`). Only https leaves
  // the app, and nothing opens a window at all.
  window.webContents.setWindowOpenHandler(({ url }) => {
    const destination = linkDestination(url);
    if (destination === "browser") void shell.openExternal(url);
    // At the panel's limit of pages the link opens nothing, as it did before.
    else if (destination === "panel") void pagesReady.then(() => { try { webPages.follow(url); } catch { /* nothing opens */ } });
    return { action: "deny" };
  });
  window.webContents.on("will-navigate", (event, url) => {
    if (!isSurfaceUrl(url, "workbench", DEV_SERVER)) event.preventDefault();
  });

  /**
   * A workbench that went away cannot answer an approval.
   *
   * Both a crash and a reload leave `agentd` waiting on a decision that its
   * dialog no longer exists to make. Telling it so is visible; leaving it is a
   * session that looks hung until the Agent's own timeout.
   */
  const settle = (reason: string) => {
    const settled = hub.rendererLost(reason);
    phone?.rendererLost();
    if (settled > 0) console.warn(`settled ${settled} pending agentd request(s): ${reason}`);
  };
  window.webContents.on("render-process-gone", (_event, details) => {
    settle(`the Synchord workbench stopped (${details.reason})`);
  });
  window.webContents.on("did-start-navigation", (_event, _url, _isInPlace, isMainFrame) => {
    if (isMainFrame) settle("the Synchord workbench reloaded before this was answered");
  });
  window.on("closed", () => {
    surfaces.delete(contentsId);
    if (workbench === window) workbench = undefined;
    beginQuit();
    browserPanes.dispose();
    webApps.dispose();
    webPages.dispose();
    desktopWindows.dispose();
  });

  void window.loadURL(pageUrl("index.html"));
  return window;
}

function sendToSurface<E extends DesktopEvent>(surface: DesktopSurface, event: E, payload: unknown): boolean {
  let delivered = false;
  for (const window of BrowserWindow.getAllWindows()) {
    if (surfaces.get(window.webContents.id) !== surface || window.webContents.isDestroyed()) continue;
    window.webContents.send(HOST_EVENT_CHANNEL, { event, payload });
    delivered = true;
  }
  return delivered;
}

/**
 * Where `agentd`'s output goes.
 *
 * Only the workbench: it is the one window that owns sessions, so it is the one
 * window a prompt, a message chunk or a reverse approval is addressed to. The
 * companion reads the status projection instead, and was never meant to see any
 * of this.
 */
function attachWorkbenchSink(): void {
  for (const side of hub.sideNames()) {
    hub.bridge(side)!.attach({
      // With two services each request says every live connection, so the workbench
      // does not take the other service's waiting requests for an ended one's.
      request: (event) => sendToSurface("workbench", "agentd-request", dualServices && hub.connectionId ? { ...event, liveConnections: hub.connectionId } : event),
      notification: (event) => void sendToSurface("workbench", "agentd-notification", event),
      // The side in front ending is the workbench's disconnection, as it was
      // with one service; the other's is its own and changes its list.
      exit: (event) => {
        phone?.serviceChanged();
        if (side === hub.primary) sendToSurface("workbench", "agentd-exit", event);
      },
      stderr: (line) => void sendToSurface("workbench", "agentd-stderr", dualServices && side !== hub.primary ? `[${hubSideName(side)}] ${line}` : line),
    });
  }
  hub.onStatus(() => {
    phone?.serviceChanged();
    sendToSurface("workbench", "agentd-services", agentdServices());
  });
}

/** Each service, for the workbench: whether both run, and how each is. */
function agentdServices() {
  return { dual: dualServices, services: hub.status() };
}

/** Where Claude's desktop app lists its conversations, on Windows only. */
function claudeDesktopList(): string | undefined {
  return process.platform === "win32" ? claudeDesktopListFolder(process.env, app.getPath("home")) : undefined;
}

/** The Windows service, connected as it is placed: no distribution, no `wsl.exe`. */
async function connectWindowsService(): Promise<unknown> {
  const servicePath = await resolveWindowsService(process.platform, embeddedWindowsService);
  try {
    const nativeHistoryLocations = claudeDesktopListLocations(process.platform, claudeDesktopList(), { windows: true });
    return await hub.connect("windows", "windows", (bridge, expectedServiceId) => bridge.connect(undefined, servicePath, {
      environment: "windows", ...(nativeHistoryLocations.length > 0 ? { nativeHistoryLocations } : {}),
      ...(dualServices ? { requireServiceScope: true, ...(expectedServiceId ? { expectedServiceId } : {}) } : {}),
    }));
  } catch (error) {
    throw windowsServiceFailure(error);
  }
}

/** The WSL service in a distribution (the default one when none is named). */
async function connectWslService(request: { distro?: string; agentdPath: string }): Promise<{ initialized: unknown; started: string | undefined }> {
  const normalized = normalizeDistro(request.distro, process.platform);
  if (!normalized.ok) throw new ConnectFailureError(normalized.reason);
  const servicePath = await resolveAgentdPath(process.platform, normalized.distro, request.agentdPath, embeddedService);
  // Blank settings start the service in WSL's default distro: which one,
  // is kept for the folder picker.
  const started = normalized.distro ?? (process.platform === "win32" ? await defaultWslDistro() : undefined);
  // The desktop apps' own stores on Windows, which agentd in WSL cannot
  // find: History lists each as its Agent's desktop store
  // (Antigravity's and Claude's).
  const nativeHistoryLocations = [
    ...codexDesktopLocations(process.platform, process.env, app.getPath("home"), started),
    ...antigravityDesktopLocations(process.platform, app.getPath("home"), started),
    ...claudeDesktopLocations(process.platform, app.getPath("home"), started),
    ...claudeDesktopListLocations(process.platform, claudeDesktopList(), { distro: started }),
  ];
  const side: ServiceSide = windowsDesktop ? "wsl" : "local";
  const initialized = await hub.connect(side, `${started ?? ""}\u0000${servicePath}`, (bridge, expectedServiceId) => bridge.connect(normalized.distro, servicePath, {
    nativeHistoryLocations, ...(windowsDesktop ? { environment: "wsl" as const } : {}),
    ...(dualServices ? { requireServiceScope: true, ...(expectedServiceId ? { expectedServiceId } : {}) } : {}),
  }));
  return { initialized, started };
}

/**
 * The side not in front, started beside it without holding the workbench up:
 * Windows' own whenever the build carries it, WSL only where it has run
 * before (a desktop that never used WSL is not made to boot it). Its failure
 * is its status, said in the connection drawer.
 */
function connectOtherSide(): void {
  if (!dualServices) return;
  const other: ServiceSide = hub.primary === "windows" ? "wsl" : "windows";
  if (hub.connected(other)) return;
  if (other === "wsl" && !preferences.get().wslDistro) return;
  const attempt = other === "windows" ? connectWindowsService() : connectWslService(wslRequest ?? { distro: preferences.get().wslDistro, agentdPath: BUNDLED_AGENTD_PATH }).then(({ started }) => {
    if (started) serviceDistro = started;
  });
  void attempt.then(() => phone?.serviceChanged(), (error: unknown) => console.warn(`the ${other} service did not start beside the other: ${error instanceof Error ? error.message : String(error)}`));
}

async function runCommand(command: DesktopCommand, payload: unknown): Promise<unknown> {
  if (isPhoneCommand(command)) return phoneCommand(phone!, command, payload);
  switch (command) {
    case "connectAgentd": {
      const request = payload as { distro?: string; agentdPath?: unknown };
      if (typeof request?.agentdPath === "string") wslRequest = { ...(request.distro ? { distro: request.distro } : {}), agentdPath: request.agentdPath };
      hub.setPrimary(primarySide());
      if (hub.primary === "windows") {
        // The Windows service, directly: no distribution, no `wsl.exe`, and
        // the Codex desktop app's store is its own Codex's, already listed.
        const initialized = await connectWindowsService();
        serviceEnvironment = "windows";
        phone?.serviceChanged();
        connectOtherSide();
        return initialized;
      }
      if (typeof request?.agentdPath !== "string") throw new ConnectFailureError("emptyPath");
      const { initialized, started } = await connectWslService({ distro: request.distro, agentdPath: request.agentdPath });
      serviceDistro = started;
      serviceEnvironment = windowsDesktop ? "wsl" : undefined;
      // What the drawer calls WSL by while the Agents run on Windows.
      if (windowsDesktop && started && preferences.get().wslDistro !== started) preferences.set({ wslDistro: started });
      phone?.serviceChanged();
      connectOtherSide();
      return initialized;
    }
    case "disconnectAgentd": {
      await hub.disconnect();
      phone?.serviceChanged();
      return undefined;
    }
    case "callAgentd": {
      const request = payload as { method?: unknown; params?: unknown; serviceId?: unknown };
      if (typeof request?.method !== "string") throw new Error("call_agentd requires a method name");
      if (request.serviceId !== undefined && (typeof request.serviceId !== "string" || !request.serviceId)) throw new Error("call_agentd takes a service id as a string");
      return await hub.call(request.method, request.params ?? null, request.serviceId ? { serviceId: request.serviceId } : undefined);
    }
    case "agentdServices":
      return agentdServices();
    case "connectAgentdService": {
      // The side not in front, started again from the connection drawer.
      const side = (payload as { side?: unknown } | null)?.side;
      if (!dualServices || (side !== "wsl" && side !== "windows")) throw new Error("connectAgentdService takes wsl or windows on a desktop that runs both");
      if (side === "windows") await connectWindowsService();
      else serviceDistro = (await connectWslService(wslRequest ?? { distro: preferences.get().wslDistro, agentdPath: BUNDLED_AGENTD_PATH })).started ?? serviceDistro;
      return agentdServices();
    }
    case "respondAgentdRequest": {
      const request = payload as { id?: unknown; result?: unknown; requestId?: string; connectionId?: string };
      if (typeof request?.id !== "number" && typeof request?.id !== "string") {
        throw new Error("the agentd request id is missing");
      }
      if ((request.requestId !== undefined && typeof request.requestId !== "string")
        || (request.connectionId !== undefined && typeof request.connectionId !== "string")) throw new Error("invalid decision identity");
      hub.respond(request.id, request.result ?? null, request.requestId, request.connectionId);
      return undefined;
    }
    case "pickWorkspacePath": {
      const request = payload as { distro?: string; environment?: unknown; asIs?: unknown } | null;
      const setting = request?.distro;
      if (request?.environment !== undefined && request.environment !== "wsl" && request.environment !== "windows") throw new Error("pickWorkspacePath takes wsl or windows");
      // The New project card's This computer: the folder stays on Windows as
      // picked, a WSL one too, which the card warns of.
      const asIs = request?.asIs === true && request.environment === "windows";
      const picked = await dialog.showOpenDialog({ properties: ["openDirectory"] });
      if (picked.canceled || picked.filePaths.length === 0) return null;
      // Otherwise, with both running, a folder inside WSL is WSL's whichever
      // side was asked.
      const insideWsl = dualServices && !asIs && /^\\\\(?:\?\\)?(?:wsl\.localhost|wsl\$)\\/i.test(picked.filePaths[0]);
      const environment = asIs ? "windows" : insideWsl ? "wsl" : dualServices && request?.environment ? request.environment as AgentEnvironment : currentEnvironment();
      if (environment === "windows") {
        const folder = windowsServiceWorkspacePath(picked.filePaths[0], { allowWsl: asIs });
        if (!folder.ok) throw new Error(folder.message);
        return folder.path;
      }
      const distro = pickerDistro(setting, serviceDistro, process.platform === "win32" && !setting?.trim() && !serviceDistro ? await defaultWslDistro() : undefined);
      const converted = workspaceToAgentPath(process.platform, picked.filePaths[0], distro);
      if (!converted.ok) throw new Error(converted.message);
      return converted.path;
    }
    case "openClaudeInsightsReport": {
      // Claude Code's /insights report in the person's browser: the one file
      // of an Agent's the host opens, named by the service for the
      // conversation, never by the page (file: links are refused in Synchord's
      // own browser).
      const sessionId = (payload as { sessionId?: unknown } | null)?.sessionId;
      if (typeof sessionId !== "string" || !sessionId || sessionId.length > 200) throw new Error("openClaudeInsightsReport takes a conversation");
      const report = await hub.call("session.claudeInsights.report", { sessionId }) as { path?: unknown } | null;
      if (typeof report?.path !== "string") return { opened: false };
      if (!isClaudeInsightsReport(report.path)) throw new Error("The service named a file that is not Claude Code's usage report.");
      const hostPath = hostPathOfAgentPath(process.platform, report.path, serviceDistro);
      if (!hostPath) throw new Error(`Claude Code's usage report is at ${report.path}, which this computer cannot open.`);
      const failure = await shell.openPath(hostPath);
      if (failure) throw new Error(failure);
      return { opened: true };
    }
    case "saveTextFile": {
      // A conversation exported: its Markdown written where the
      // person chooses in the system's Save dialog, which itself asks before
      // replacing a file. Nothing is written without that choice.
      const request = payload as { defaultName?: unknown; text?: unknown } | null;
      if (typeof request?.text !== "string" || request.text.length > 32 * 1024 * 1024) throw new Error("saveTextFile takes the text to save");
      const chosen = await dialog.showSaveDialog({
        defaultPath: join(app.getPath("downloads"), exportFileName(typeof request.defaultName === "string" ? request.defaultName : "")),
        filters: [{ name: "Markdown", extensions: ["md"] }],
      });
      if (chosen.canceled || !chosen.filePath) return null;
      await writeFile(chosen.filePath, request.text, "utf8");
      return chosen.filePath;
    }
    case "agentWorkspacePath": {
      // Where a conversation of another desktop app worked, for the Agents:
      // a copy of it continues there unless the person picks a folder.
      const request = payload as { path?: unknown; environment?: unknown } | null;
      const recorded = request?.path;
      if (typeof recorded !== "string" || !recorded.trim() || recorded.length > 4096) throw new Error("agentWorkspacePath takes the recorded folder");
      const environment = dualServices && (request?.environment === "wsl" || request?.environment === "windows") ? request.environment : currentEnvironment();
      return agentPathForForeignWorkspace(process.platform, recorded, serviceDistro, environment);
    }
    case "probeWslHost": {
      const environment = agentEnvironment();
      return await probeHost(payload as { distro?: string; agentdPath: string }, embeddedService, environment ? { environment, service: embeddedWindowsService } : undefined);
    }
    case "installEmbeddedAgentd":
      if (agentEnvironment() === "windows") throw new Error("The Windows service runs as the installer placed it; there is nothing to install into WSL.");
      return await installEmbeddedAgentd(payload as { distro?: string; agentdPath: string }, embeddedService);
    case "agentEnvironment":
      return agentEnvironmentSetting();
    case "setAgentEnvironment": {
      const environment = (payload as { environment?: unknown } | null)?.environment;
      if (environment !== "wsl" && environment !== "windows" && environment !== "ask") throw new Error("setAgentEnvironment takes wsl, windows or ask");
      if (!windowsDesktop) throw new Error("Only a Windows desktop chooses where the Agents run.");
      if (environment === "windows" && !embeddedWindowsService.available) throw new Error(encodeConnectFailure(connectFailure("windowsServiceMissing")));
      // Saved for the next connection; the running service, if any, stays
      // what it is until the workbench restarts it. With both running, the
      // other side comes to the front at once: nothing restarts.
      preferences.set({ agentEnvironment: environment });
      if (environment !== "ask") hub.setPrimary(primarySide());
      return agentEnvironmentSetting();
    }
    case "installWsl":
      return await startWslInstall((payload as { kind?: unknown } | null)?.kind);
    case "setWindowChrome": {
      const colors = chromeColors(payload);
      const overlay = process.platform === "win32" && Boolean(workbench) && !workbench!.isDestroyed();
      if (colors && overlay) workbench!.setTitleBarOverlay({ ...colors, height: TITLE_BAR_HEIGHT });
      const kept = preferences.get().windowChrome;
      if (colors && overlay && (payload as { remember?: unknown }).remember === true
        && (kept?.color !== colors.color || kept?.symbolColor !== colors.symbolColor)) preferences.set({ windowChrome: colors });
      return { overlay };
    }
    case "publishMachineStatus": {
      machineStatus = sanitizeMachineStatus(payload as MachineStatus);
      sendToSurface("companion", "machine-status", machineStatus);
      return undefined;
    }
    case "getMachineStatus":
      return machineStatus;
    case "windowsTool":
      return { available: windowsDesktop, enabled: windowsToolOn() };
    case "setWindowsTool": {
      const request = payload as { enabled?: unknown };
      if (typeof request?.enabled !== "boolean") throw new Error("setWindowsTool requires enabled");
      preferences.set({ windowsTool: request.enabled });
      hostCapabilities.windowsToolsV1 = windowsToolOn();
      // Conversations started from now follow at once; one already running
      // keeps the tool offered, and the host refuses its calls (WindowsTools).
      if (hub.connectionId !== null) await hub.call("desktop.capabilities", hostCapabilities).catch(() => undefined);
      return { available: windowsDesktop, enabled: windowsToolOn() };
    }
    case "agentBrowser":
      return agentBrowserSetting();
    case "setAgentBrowser": {
      const request = payload as { visible?: unknown };
      if (typeof request?.visible !== "boolean") throw new Error("setAgentBrowser requires visible");
      preferences.set({ agentBrowserWindow: request.visible });
      // The running one cannot change mode: it closes, and Antigravity's next
      // use of a browser starts it the new way.
      await agentBrowser.close();
      return agentBrowserSetting();
    }
    case "windowBehavior":
      return windowBehavior();
    case "setWindowBehavior": {
      const request = (payload ?? {}) as { closeToTray?: unknown; trayLabels?: unknown; editLabels?: unknown };
      if (request.closeToTray !== undefined) {
        if (typeof request.closeToTray !== "boolean") throw new Error("setWindowBehavior takes closeToTray as a boolean");
        preferences.set({ closeToTray: request.closeToTray });
        trayPresence.refresh();
      }
      if (request.trayLabels !== undefined) {
        if (!validTrayLabels(request.trayLabels)) throw new Error("The notification area icon's menu takes two short labels.");
        trayPresence.setLabels(request.trayLabels);
      }
      if (request.editLabels !== undefined) {
        if (!validEditMenuLabels(request.editLabels)) throw new Error("The right-click menu takes eight short labels.");
        editMenuLabels = request.editLabels;
      }
      return windowBehavior();
    }
    case "usageHomes": {
      // The Agents run in WSL; the same Agents run on Windows keep their
      // records under the Windows user's home, which WSL sees under /mnt.
      // Run on Windows, that home is the Agents' own, and WSL's is read
      // through \\wsl.localhost, so that both sides are counted wherever
      // the Agents run.
      if (!windowsDesktop) return [];
      if (currentEnvironment() === "windows") {
        const distro = serviceDistro ?? preferences.get().wslDistro ?? await defaultWslDistro();
        const home = distro ? await wslHomeForWindows(distro) : undefined;
        return home ? [home] : [];
      }
      const home = windowsWorkspaceToAgentPath(app.getPath("home"), serviceDistro);
      return home.ok ? [home.path] : [];
    }
    case "systemUserName": {
      try {
        const name = userInfo().username.trim();
        return name ? name.slice(0, 48) : null;
      } catch {
        return null;
      }
    }
    case "setCompanionVisible": {
      const visible = (payload as { visible?: unknown })?.visible;
      if (typeof visible !== "boolean") throw new Error("Companion visibility must be a boolean.");
      // An acceptance run's companion is off every screen, like its workbench.
      return desktopWindows.setCompanionVisible(visible);
    }
    case "companionDrag": {
      const { drag, dx, dy } = (payload ?? {}) as { drag?: unknown; dx?: unknown; dy?: unknown };
      if (typeof drag !== "number" || !Number.isSafeInteger(drag) || drag < 0
        || typeof dx !== "number" || typeof dy !== "number" || !Number.isFinite(dx) || !Number.isFinite(dy)
        || Math.abs(dx) > 100000 || Math.abs(dy) > 100000) throw new Error("A companion drag is its number and two finite distances.");
      return desktopWindows.dragCompanion(drag, dx, dy);
    }
    case "companionMenu": {
      const { open, close } = (payload ?? {}) as { open?: unknown; close?: unknown };
      const label = (value: unknown) => typeof value === "string" && value.length > 0 && value.length <= 80 && !/[\u0000-\u001f]/.test(value);
      if (!label(open) || !label(close)) throw new Error("The companion menu takes two short labels.");
      return desktopWindows.companionMenu({ open: open as string, close: close as string });
    }
    case "companionLayout": {
      const { width, height, anchor } = (payload ?? {}) as { width?: unknown; height?: unknown; anchor?: unknown };
      const within = (value: unknown, [least, most]: readonly [number, number]) => typeof value === "number" && Number.isInteger(value) && value >= least && value <= most;
      if (!within(width, COMPANION_WINDOW_LIMITS.width) || !within(height, COMPANION_WINDOW_LIMITS.height)) throw new Error("A companion layout is a whole width and height within the companion window's limits.");
      if (anchor !== undefined && !COMPANION_ANCHORS.includes(anchor as CompanionAnchor)) throw new Error("A companion layout's anchor is the bottom's middle or one of its corners.");
      return desktopWindows.layoutCompanion(width as number, height as number, anchor as CompanionAnchor | undefined);
    }
    case "companionPointerThrough": {
      const through = (payload as { through?: unknown })?.through;
      if (typeof through !== "boolean") throw new Error("Letting clicks through the companion is a boolean.");
      return desktopWindows.companionPointerThrough(through);
    }
    case "companionShowWorkbench":
      return desktopWindows.showWorkbench();
    case "companionNudge": {
      const { dx, dy } = (payload ?? {}) as { dx?: unknown; dy?: unknown };
      if (typeof dx !== "number" || typeof dy !== "number" || !Number.isFinite(dx) || !Number.isFinite(dy)
        || Math.abs(dx) > 4000 || Math.abs(dy) > 4000) throw new Error("A companion nudge is two finite distances.");
      return desktopWindows.nudgeCompanion(dx, dy);
    }
    case "companionPlace":
      return desktopWindows.companionPlace();
    case "systemIdleSeconds":
      return powerMonitor.getSystemIdleTime();
    // The workbench decides each of these; the host only holds them to what
    // the companion was shown (companionRequests.ts).
    case "companionReply":
      sendToSurface("workbench", "companion-reply", companionReply(payload, machineStatus));
      return undefined;
    case "companionAnswerApproval":
      sendToSurface("workbench", "companion-answer-approval", companionAnswer(payload, machineStatus));
      return undefined;
    case "companionDropFiles": {
      const drop = companionDrop(payload, machineStatus);
      desktopWindows.showWorkbench();
      sendToSurface("workbench", "companion-drop-files", drop);
      return undefined;
    }
    case "companionOpenSession": {
      const id = (payload as { sessionId?: unknown })?.sessionId;
      if (typeof id !== "string" || !machineStatus.sessions.some((entry) => entry.sessionId === id)) throw new Error("This session is no longer in the companion status.");
      return desktopWindows.openSession(id);
    }
    case "webAppList":
      return webApps.list();
    case "webAppSetBounds": {
      const request = payload as { app?: unknown; bounds?: unknown };
      return webApps.setBounds(request?.app, request?.bounds ?? null);
    }
    case "webAppNavigate": {
      const request = payload as { app?: unknown; action?: unknown };
      return webApps.navigate(request?.app, request?.action);
    }
    case "webAppOpenExternal":
      return webApps.openExternal((payload as { app?: unknown })?.app);
    case "webAppClose":
      return webApps.close((payload as { app?: unknown })?.app);
    case "webPageList":
      return webPages.list();
    case "webPageOpen":
      await pagesReady;
      return webPages.open((payload as { url?: unknown })?.url);
    case "webPageSetBounds": {
      const request = payload as { page?: unknown; bounds?: unknown };
      return webPages.setBounds(request?.page, request?.bounds ?? null);
    }
    case "webPageLoad": {
      const request = payload as { page?: unknown; url?: unknown };
      return webPages.load(request?.page, request?.url);
    }
    case "webPageNavigate": {
      const request = payload as { page?: unknown; action?: unknown };
      return webPages.navigate(request?.page, request?.action);
    }
    case "webPageOpenExternal":
      return webPages.openExternal((payload as { page?: unknown })?.page);
    case "webPageClose":
      return webPages.close((payload as { page?: unknown })?.page);
    case "webPageFind": {
      const request = payload as { page?: unknown; text?: unknown; forward?: unknown; findNext?: unknown };
      return webPages.find(request?.page, request?.text, request?.forward, request?.findNext);
    }
    case "webPageStopFind":
      return webPages.stopFind((payload as { page?: unknown })?.page);
    case "webPageZoom": {
      const request = payload as { page?: unknown; action?: unknown };
      return webPages.zoom(request?.page, request?.action);
    }
    case "webPageShare": {
      const request = payload as { page?: unknown; sessionId?: unknown };
      if (typeof request?.sessionId !== "string") throw new Error("A page is lent to a conversation.");
      return browserPanes.share(request.sessionId, webPages.lend(request.page));
    }
    case "webPageUnshare": {
      const page = (payload as { page?: unknown })?.page;
      if (typeof page === "string") browserPanes.unshare(page);
      return undefined;
    }
    case "webPagePick":
      return webPages.pick((payload as { page?: unknown })?.page);
    case "webPageStopPick":
      return webPages.stopPick((payload as { page?: unknown })?.page);
    case "companionPackStatus":
      return companionPacks.status((payload as { pet?: unknown })?.pet);
    case "companionPackDownload":
      return companionPacks.download((payload as { pet?: unknown })?.pet);
    case "companionPackCancel":
      return companionPacks.cancel((payload as { pet?: unknown })?.pet);
    case "companionPackRemove":
      return await companionPacks.remove((payload as { pet?: unknown })?.pet);
    case "webBrowserSettings":
      return webBrowser.get();
    case "setWebBrowserSettings":
      return webBrowser.set(payload);
    case "webPagesClearData":
      await webPages.clearData();
      await webFavicons.clear();
      return webHistory.clear();
    case "webDownloadList":
      return webDownloads.list();
    case "webDownloadCancel":
      return webDownloads.cancel((payload as { id?: unknown })?.id);
    case "webDownloadShow":
      return webDownloads.show((payload as { id?: unknown })?.id);
    case "webDownloadsClear":
      return webDownloads.clear();
    case "webHistoryList": {
      const request = payload as { query?: unknown; limit?: unknown };
      return webHistory.list(request?.query, request?.limit);
    }
    case "webHistoryClear":
      return webHistory.clear();
    case "webHistoryRemove": {
      const request = payload as { url?: unknown; visitedAtMs?: unknown };
      return webHistory.remove(request?.url, request?.visitedAtMs);
    }
    case "webFavicon":
      return webFavicons.icon((payload as { url?: unknown })?.url);
    case "browserList":
      return browserPanes.list();
    case "browserOpen": {
      const request = payload as { sessionId?: unknown; url?: unknown };
      return browserPanes.open(String(request?.sessionId ?? ""), String(request?.url ?? ""));
    }
    case "browserClose":
      return browserPanes.close((payload as { browserId?: unknown })?.browserId);
    case "browserSetBounds": {
      const request = payload as { browserId?: unknown; bounds?: unknown };
      return browserPanes.setBounds(request?.browserId, request?.bounds ?? null);
    }
    case "browserNavigate": {
      const request = payload as { browserId?: unknown; url?: unknown };
      return await browserPanes.navigate(request?.browserId, request?.url);
    }
    case "browserInspect":
      return await browserPanes.inspect((payload as { browserId?: unknown })?.browserId);
    case "browserClick": {
      const request = payload as { browserId?: unknown; ref?: unknown };
      return await browserPanes.click(request?.browserId, request?.ref);
    }
    case "browserType": {
      const request = payload as { browserId?: unknown; ref?: unknown; text?: unknown };
      return await browserPanes.type(request?.browserId, request?.ref, request?.text);
    }
    case "browserScreenshot":
      return await browserPanes.screenshot((payload as { browserId?: unknown })?.browserId);
    case "browserSetOwner": {
      const request = payload as { browserId?: unknown; owner?: unknown };
      return browserPanes.setOwner(request?.browserId, request?.owner);
    }
    case "browserStop":
      return browserPanes.stop((payload as { browserId?: unknown })?.browserId);
    default:
      throw new Error(`${command} is not implemented by the Electron desktop host yet.`);
  }
}

function registerIpc(): void {
  ipcMain.handle(HOST_COMMAND_CHANNEL, async (event, raw: unknown): Promise<HostResult> => {
    const surface = surfaces.get(event.sender.id);
    const request = raw as HostCommandRequest | undefined;
    if (!surface || event.senderFrame !== event.sender.mainFrame
        || !isSurfaceUrl(event.senderFrame.url, surface, DEV_SERVER)
        || !request || typeof request.command !== "string") {
      return { ok: false, error: "Synchord rejected a desktop command from an unknown window." };
    }
    if (!(SURFACE_COMMANDS[surface] as readonly string[]).includes(request.command)) {
      return { ok: false, error: `${request.command} is not available to the ${surface} window.` };
    }
    try {
      const value = await runCommand(request.command as DesktopCommand, request.payload);
      return { ok: true, value: value === undefined ? null : value };
    } catch (error) {
      // The message and nothing else. `wslHost.ts` parses a connect failure back
      // out of this string, and any wrapper around it degrades a precise,
      // actionable error into "Synchord could not start wsl.exe". A service's
      // refusal keeps its code and data beside it, for the workbench to name.
      const said = error instanceof Error ? error.message : String(error);
      return error instanceof AgentdRpcError
        ? { ok: false, error: said, code: error.code, ...(error.data === undefined ? {} : { data: error.data }) }
        : { ok: false, error: said };
    }
  });
}

/**
 * A menu the user does not see, for the shortcuts they expect.
 *
 * Without role-based items the platform's editing accelerators are not
 * registered, and the menu bar is hidden so the window still looks like the one
 * they had. Nothing here is a Synchord command.
 */
function applyMenu(): void {
  Menu.setApplicationMenu(
    Menu.buildFromTemplate([
      {
        label: "Edit",
        submenu: [
          { role: "undo" },
          { role: "redo" },
          { type: "separator" },
          { role: "cut" },
          { role: "copy" },
          { role: "paste" },
          { role: "selectAll" },
        ],
      },
      {
        label: "View",
        submenu: [
          { role: "reload" },
          { role: "toggleDevTools" },
          { type: "separator" },
          { role: "resetZoom" },
          { role: "zoomIn" },
          { role: "zoomOut" },
          { type: "separator" },
          { role: "togglefullscreen" },
        ],
      },
    ]),
  );
}

function hardenSession(): void {
  const defaults = session.defaultSession;
  // The workbench writes to the clipboard when the user exports evidence, and
  // reads it when they paste into a terminal from its menu. It also lists the
  // computer's fonts, for Settings > Appearance > "Another font". Reading and
  // listing are the workbench's alone; nothing else is granted.
  const granted = (contents: WebContents | null, permission: string) =>
    permission === "clipboard-sanitized-write" ||
    ((permission === "clipboard-read" || permission === "local-fonts") && contents !== null && surfaces.get(contents.id) === "workbench");
  defaults.setPermissionRequestHandler((contents, permission, callback) => {
    callback(granted(contents, permission));
  });
  defaults.setPermissionCheckHandler((contents, permission) => granted(contents, permission));
}

/** Stop the service once, however many callers ask. */
function stopService(): Promise<void> {
  stopping ??= (async () => {
    hub.settlePendingReverse("Synchord is closing");
    await Promise.all([phone?.stop(), hub.disconnect(), agentBrowser.close(), webBrowser.get().cookiesUntilQuit ? forgetPageCookies() : undefined]);
  })();
  return stopping;
}

/** Start the one shutdown, whichever quit path arrived first. */
function beginQuit(): void {
  if (quitScheduled) return;
  quitScheduled = true;
  // Whatever asked for the quit, the window closes now instead of hiding.
  trayPresence.release();
  windowsHelper.stop();
  void stopService().finally(() => {
    serviceStopped = true;
    setTimeout(() => app.quit(), 0);
  });
}

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (!workbench) return;
    if (workbench.isMinimized()) workbench.restore();
    workbench.show();
    workbench.focus();
  });

  void app.whenReady().then(() => {
    // Only the instance holding the lock opens the profile's authorization store.
    phone = new PhoneGateway({
      directory: join(app.getPath("userData"), "phone"),
      staticRoot: join(rendererRoot, "phone"),
      encryption: {
        available: () => safeStorage.isEncryptionAvailable() && (process.platform !== "linux" || safeStorage.getSelectedStorageBackend() !== "basic_text"),
        encrypt: (text) => safeStorage.encryptString(text), decrypt: (bytes) => safeStorage.decryptString(bytes),
      },
      pickFcmFile: async () => {
        if (!workbench || workbench.isDestroyed()) return undefined;
        const result = await dialog.showOpenDialog(workbench, { title: "Choose Firebase service-account JSON",
          properties: ["openFile"], filters: [{ name: "Firebase service-account JSON", extensions: ["json"] }] });
        return result.canceled ? undefined : result.filePaths[0];
      },
      workflowStop: (event) => sendToSurface("workbench", "phone-workflow-stop", event),
      sessionsChanged: (event) => { sendToSurface("workbench", "phone-sessions-changed", event); },
      tailscale: () => {
        const cli = findTailscale();
        return cli ? tailscaleExec(cli) : undefined;
      },
      // Both sides, where both run: the phone's accounts page shows one at a time.
      service: () => ({ connected: hub.connectionId !== null, connectionId: hub.connectionId,
        ...(dualServices ? { sides: hub.status().filter((entry) => entry.side !== "local").map((entry) => ({ side: entry.side as "wsl" | "windows", connected: entry.state === "connected" })) } : {}) }),
      bridge: hub,
      status: (status) => void sendToSurface("workbench", "phone-status", status),
    });
    void phone.restore();
    registerRendererProtocol();
    hardenSession();
    webDownloads.attach(session.fromPartition(WEB_PAGE_PARTITION));
    if (webBrowser.get().cookiesUntilQuit) pagesReady = forgetPageCookies();
    companionPacks.update();
    applyMenu();
    registerIpc();
    attachWorkbenchSink();
    // WSL is started early only for a desktop that will use it.
    if (agentEnvironment() !== "windows") prewarmBundledAgentd(process.platform, embeddedService);
    workbench = createWorkbench();
  });

  // Closing the workbench exits, as it did on the previous host: no companion
  // may keep the process alive with nothing visible.
  app.on("window-all-closed", () => beginQuit());

  /**
   * Stop the service before the process goes, exactly once.
   *
   * Closing the last window and calling `app.quit()` both start a quit, and
   * both arrive here. The graceful path has to run first -- `agentd` receives a
   * shutdown, then stdin EOF, and only an unresponsive one is killed, because
   * on Windows killing `wsl.exe` is not proof the Linux side ended -- so the
   * first quit is deferred and re-issued when cleanup is done.
   *
   * The re-issue is on a later tick, and it is the whole reason this is a state
   * machine rather than two handlers. Measured on a real build: quitting again
   * from inside the quit sequence leaves Electron with `quit` emitted and the
   * process still running, with the workbench gone and nothing to close. A
   * desktop that survives its own last window is the defect this prevents.
   */
  app.on("before-quit", (event) => {
    if (serviceStopped) return;
    event.preventDefault();
    beginQuit();
  });
}

export { runCommand, encodeConnectFailure, connectFailure, DESKTOP_CONTRACT_VERSION };
