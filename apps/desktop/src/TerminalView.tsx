import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent } from "react";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Terminal, type IDisposable, type ITheme } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

import type { CloseTerminalParams } from "./generated/CloseTerminalParams";
import type { AgentAuthActionId } from "./generated/AgentAuthActionId";
import type { AgentKind } from "./generated/AgentKind";
import type { AgentPath } from "./generated/AgentPath";
import type { TerminalOwner } from "./generated/TerminalOwner";
import type { OpenTerminalParams } from "./generated/OpenTerminalParams";
import type { OpenTerminalResponse } from "./generated/OpenTerminalResponse";
import type { ResizeTerminalParams } from "./generated/ResizeTerminalParams";
import type { SessionId } from "./generated/SessionId";
import type { TerminalExitNotification } from "./generated/TerminalExitNotification";
import type { TerminalId } from "./generated/TerminalId";
import type { TerminalOutputNotification } from "./generated/TerminalOutputNotification";
import type { TerminalProfile } from "./generated/TerminalProfile";
import type { StartAgentAuthParams } from "./generated/StartAgentAuthParams";
import type { StartAgentAuthResponse } from "./generated/StartAgentAuthResponse";
import type { WriteTerminalParams } from "./generated/WriteTerminalParams";
import { callAgentd, listenAgentdNotifications, type AgentdNotificationEvent, type UnlistenFn } from "./rpc";
import type { MonoFontFamily } from "./desktopSettings";
import { useUiText } from "./locale";
import { urlLinkProvider } from "./terminalLinks";

type Theme = "dark" | "light";
type TerminalState = "opening" | "ready" | "exited";

interface TerminalViewProps {
  active: boolean;
  /** `serviceId`: a sign-in on the side not in front, run by that side's service. */
  auth?: { agent: AgentKind; action: AgentAuthActionId; serviceId?: string };
  onError: (error: unknown) => void;
  onExit?: (notification: TerminalExitNotification) => void;
  onTitle?: (title: string) => void;
  profile?: TerminalProfile;
  sessionId?: SessionId;
  /** Used when there is no session: the terminal belongs to the workspace. */
  workspacePath?: AgentPath;
  theme: Theme;
  fontFamily?: MonoFontFamily;
  fontSize?: number;
  deferred?: boolean;
  /** Where its shell runs, said beside it: WSL or Windows; nothing on a desktop with one place. */
  place?: string;
}

const terminalThemes: Record<Theme, ITheme> = {
  dark: {
    background: "#0c1016",
    foreground: "#cbd3dc",
    cursor: "#7ee2b8",
    cursorAccent: "#06130e",
    selectionBackground: "#29443c",
    black: "#11151b",
    red: "#ff6b7d",
    green: "#7ee2b8",
    yellow: "#f2c66d",
    blue: "#8ea9ff",
    magenta: "#b795f5",
    cyan: "#74d7e8",
    white: "#e8edf2",
  },
  light: {
    background: "#f7f9fb",
    foreground: "#26323d",
    cursor: "#147c5a",
    cursorAccent: "#ffffff",
    selectionBackground: "#c9ded7",
    black: "#172029",
    red: "#c73850",
    green: "#147c5a",
    yellow: "#9a6811",
    blue: "#4268b3",
    magenta: "#7954a8",
    cyan: "#167289",
    white: "#f7f9fb",
  },
};

const terminalFonts: Record<MonoFontFamily, string> = {
  system_mono: '"SFMono-Regular", "Cascadia Code", Consolas, monospace',
  cascadia: '"Cascadia Code", Consolas, monospace',
  consolas: 'Consolas, "Liberation Mono", monospace',
};

/** Where the terminal menu opened, and what it can act on there. */
interface TerminalMenu {
  x: number;
  y: number;
  link?: string;
  selection: boolean;
}

/**
 * The clipboard action a key chord means in a terminal, if any.
 *
 * Ctrl+C copies only while text is selected, so without a selection it still
 * interrupts the program; Ctrl+Shift+C always copies. Ctrl+V and Ctrl+Shift+V
 * paste instead of sending ^V -- an Agent's sign-in asks for a pasted code.
 */
export function terminalClipboardChord(
  event: Pick<KeyboardEvent, "altKey" | "ctrlKey" | "key" | "metaKey" | "shiftKey">,
  hasSelection: boolean,
): "copy" | "paste" | undefined {
  if (event.altKey || !(event.ctrlKey || event.metaKey)) return undefined;
  const key = event.key.toLowerCase();
  if (key === "c" && (event.shiftKey || event.metaKey || hasSelection)) return "copy";
  if (key === "v") return "paste";
  return undefined;
}

/** The host sends https to the user's browser, plain http to a page of the panel's, and opens nothing else. */
function openLink(uri: string) {
  window.open(uri, "_blank", "noopener,noreferrer");
}

const onMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
const shortcutKey = onMac ? "Meta" : "Control";
const shortcutLabel = onMac ? "⌘" : "Ctrl+";

export function TerminalView({ active, auth, deferred = false, fontFamily = "system_mono", fontSize = 12, onError, onExit, onTitle, place, profile = "default_shell", sessionId, theme, workspacePath }: TerminalViewProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const terminalRef = useRef<Terminal | undefined>(undefined);
  const fitRef = useRef<FitAddon | undefined>(undefined);
  const terminalIdRef = useRef<TerminalId | undefined>(undefined);
  const onExitRef = useRef(onExit);
  const onTitleRef = useRef(onTitle);
  const [state, setState] = useState<TerminalState>(deferred ? "exited" : "opening");
  const [generation, setGeneration] = useState(0);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const searchRef = useRef<SearchAddon | undefined>(undefined);
  const menuText = useUiText().terminalMenu;
  const text = useUiText().terminal;
  // The exit line in the reader's language, for a listener set up once (the UI audit of 2026-11-21).
  const exitLineRef = useRef(text.exitLine);
  exitLineRef.current = text.exitLine;
  const menuTextRef = useRef(menuText);
  const onErrorRef = useRef(onError);
  const hoveredLinkRef = useRef<string | undefined>(undefined);
  const surfaceRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [menu, setMenu] = useState<TerminalMenu>();

  useEffect(() => {
    menuTextRef.current = menuText;
    onErrorRef.current = onError;
  }, [menuText, onError]);

  const copyText = useCallback((value: string) => {
    if (!value) return;
    void (async () => navigator.clipboard.writeText(value))()
      .catch(() => onErrorRef.current(new Error(menuTextRef.current.copyFailed)));
  }, []);

  const copySelection = useCallback(() => {
    const terminal = terminalRef.current;
    const selected = terminal?.getSelection() ?? "";
    if (!terminal || !selected) return;
    terminal.clearSelection();
    copyText(selected);
  }, [copyText]);

  const pasteClipboard = useCallback(() => {
    void (async () => {
      const value = await navigator.clipboard.readText();
      const terminal = terminalRef.current;
      if (value && terminal && !terminal.options.disableStdin) terminal.paste(value);
    })().catch(() => onErrorRef.current(new Error(menuTextRef.current.pasteFailed)));
  }, []);

  useEffect(() => {
    if (terminalRef.current) {
      terminalRef.current.options.theme = terminalThemes[theme];
      terminalRef.current.options.fontFamily = terminalFonts[fontFamily];
      terminalRef.current.options.fontSize = fontSize;
      fitRef.current?.fit();
    }
  }, [fontFamily, fontSize, theme]);

  useEffect(() => {
    onExitRef.current = onExit;
    onTitleRef.current = onTitle;
  }, [onExit, onTitle]);

  useEffect(() => {
    if (!active) return;
    const frame = requestAnimationFrame(() => {
      const fit = fitRef.current;
      const host = hostRef.current;
      const terminal = terminalRef.current;
      if (!fit || !host || !terminal || host.clientWidth === 0 || host.clientHeight === 0) return;
      fit.fit();
      terminal.focus();
      const terminalId = terminalIdRef.current;
      if (terminalId) {
        const params: ResizeTerminalParams = {
          terminalId,
          cols: Math.max(1, terminal.cols),
          rows: Math.max(1, terminal.rows),
        };
        void callAgentd("terminal.resize", params).catch((cause) => onError(cause));
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [active, onError]);

  useEffect(() => {
    if (deferred && generation === 0) return;
    const host = hostRef.current;
    if (!host) return;

    let disposed = false;
    let terminalId: TerminalId | undefined;
    let unlisten: UnlistenFn | undefined;
    let inputSubscription: IDisposable | undefined;
    let resizeObserver: ResizeObserver | undefined;
    let writeQueue: Promise<unknown> = Promise.resolve();
    const pendingNotifications: AgentdNotificationEvent[] = [];
    // A plain click opens a link in the user's browser. xterm's default asked
    // with confirm() on any button, so a right-click or a drag across a
    // sign-in URL raised a dialog, and then opened a blank window the host
    // refuses: the link never opened and could not be selected.
    const linkEvents = {
      activate: (event: MouseEvent, uri: string) => {
        if (event.button === 0 && !terminal.hasSelection()) openLink(uri);
      },
      hover: (_event: MouseEvent, uri: string) => {
        hoveredLinkRef.current = uri;
      },
      leave: () => {
        hoveredLinkRef.current = undefined;
      },
    };
    const terminal = new Terminal({
      allowProposedApi: false,
      convertEol: false,
      cursorBlink: true,
      cursorStyle: "bar",
      fontFamily: terminalFonts[fontFamily],
      fontSize,
      lineHeight: 1.25,
      scrollback: 5_000,
      theme: terminalThemes[theme],
      linkHandler: linkEvents,
    });
    terminal.registerLinkProvider(urlLinkProvider(terminal, linkEvents));
    terminal.attachCustomKeyEventHandler((event) => {
      const chord = terminalClipboardChord(event, terminal.hasSelection());
      if (!chord) return true;
      if (chord === "copy" && event.type === "keydown") {
        event.preventDefault();
        copySelection();
      }
      // A paste is left to the browser: its paste event reaches xterm, which
      // brackets the text for a program that asked for bracketed paste.
      return false;
    });
    const fit = new FitAddon();
    const search = new SearchAddon();
    terminal.loadAddon(fit);
    terminal.loadAddon(search);
    terminal.open(host);
    terminalRef.current = terminal;
    fitRef.current = fit;
    searchRef.current = search;
    setState("opening");

    async function closeTerminal(id: TerminalId) {
      const params: CloseTerminalParams = { terminalId: id };
      await callAgentd("terminal.close", params);
    }

    void (async () => {
      function handleNotification(payload: AgentdNotificationEvent) {
        if (payload.method === "terminal.output") {
          const notification = payload.params as TerminalOutputNotification;
          if (!terminalId) {
            if (pendingNotifications.length < 256) pendingNotifications.push(payload);
          } else if (notification.terminalId === terminalId) {
            const bytes = new Uint8Array(notification.data);
            terminal.write(bytes);
          }
        } else if (payload.method === "terminal.exit") {
          const notification = payload.params as TerminalExitNotification;
          if (!terminalId) {
            if (pendingNotifications.length < 256) pendingNotifications.push(payload);
          } else if (notification.terminalId === terminalId) {
            setState("exited");
            terminal.options.disableStdin = true;
            terminal.writeln(`\r\n\x1b[2m${exitLineRef.current(notification.exitCode, notification.signal)}\x1b[0m`);
            onExitRef.current?.(notification);
          }
        }
      }
      unlisten = await listenAgentdNotifications(handleNotification);
      if (disposed) {
        unlisten();
        return;
      }

      if (host.clientWidth > 0 && host.clientHeight > 0) fit.fit();
      const cols = Math.max(1, terminal.cols);
      const rows = Math.max(1, terminal.rows);
      let opened: OpenTerminalResponse | StartAgentAuthResponse;
      if (auth) {
        const params: StartAgentAuthParams = { agent: auth.agent, action: auth.action, cols, rows };
        opened = auth.serviceId ? await callAgentd<StartAgentAuthResponse>("agent.auth.start", params, auth.serviceId) : await callAgentd<StartAgentAuthResponse>("agent.auth.start", params);
      } else {
        // A session owns the terminal when there is one; otherwise the
        // workspace does, which is what lets a terminal open before any Agent
        // is running in it.
        const owner: TerminalOwner = sessionId
          ? { type: "session", session_id: sessionId }
          : workspacePath
            ? { type: "workspace", workspace_path: workspacePath }
            : (() => { throw new Error("terminal launch requires a session, a workspace, or an Agent auth action"); })();
        const params: OpenTerminalParams = { owner, cols, rows, profile };
        opened = await callAgentd<OpenTerminalResponse>("terminal.open", params);
        onTitleRef.current?.(opened.title);
      }
      terminalId = opened.terminalId;
      terminalIdRef.current = opened.terminalId;
      for (const notification of pendingNotifications) handleNotification(notification);
      pendingNotifications.length = 0;
      if (disposed) {
        await closeTerminal(opened.terminalId).catch(() => undefined);
        return;
      }
      setState("ready");
      if (active) terminal.focus();

      inputSubscription = terminal.onData((data) => {
        if (!terminalId) return;
        const writeParams: WriteTerminalParams = { terminalId, data };
        writeQueue = writeQueue
          .then(() => callAgentd("terminal.write", writeParams))
          .catch((cause) => onError(cause));
      });
      // Like the app's other measured views, a document without the observer
      // (a headless render) keeps the terminal's opening size.
      resizeObserver = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(() => {
        if (!terminalId || disposed || host.clientWidth === 0 || host.clientHeight === 0) return;
        fit.fit();
        const resizeParams: ResizeTerminalParams = {
          terminalId,
          cols: Math.max(1, terminal.cols),
          rows: Math.max(1, terminal.rows),
        };
        void callAgentd("terminal.resize", resizeParams).catch((cause) => onError(cause));
      });
      resizeObserver?.observe(host);
    })().catch((cause) => {
      if (!disposed) {
        setState("exited");
        terminal.writeln(`\r\n\x1b[31m[failed to open terminal: ${cause instanceof Error ? cause.message : String(cause)}]\x1b[0m`);
        onError(cause);
      }
    });

    return () => {
      disposed = true;
      resizeObserver?.disconnect();
      inputSubscription?.dispose();
      unlisten?.();
      if (terminalId) void closeTerminal(terminalId).catch(() => undefined);
      terminal.dispose();
      hoveredLinkRef.current = undefined;
      setMenu(undefined);
      terminalRef.current = undefined;
      fitRef.current = undefined;
      searchRef.current = undefined;
      terminalIdRef.current = undefined;
    };
  }, [auth?.action, auth?.agent, auth?.serviceId, copySelection, deferred, generation, onError, profile, sessionId, workspacePath]);

  useLayoutEffect(() => {
    const element = menuRef.current;
    const surface = surfaceRef.current;
    if (!menu || !element || !surface) return;
    // Keep the whole menu inside the terminal, which clips what overflows it.
    element.style.left = `${Math.max(4, Math.min(menu.x, surface.clientWidth - element.offsetWidth - 4))}px`;
    element.style.top = `${Math.max(4, Math.min(menu.y, surface.clientHeight - element.offsetHeight - 4))}px`;
    element.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus();
  }, [menu]);

  useEffect(() => {
    if (!menu) return;
    const dismiss = (event: Event) => {
      if (!(event.target instanceof Node && menuRef.current?.contains(event.target))) setMenu(undefined);
    };
    document.addEventListener("pointerdown", dismiss, true);
    document.addEventListener("focusin", dismiss, true);
    return () => {
      document.removeEventListener("pointerdown", dismiss, true);
      document.removeEventListener("focusin", dismiss, true);
    };
  }, [menu]);

  function openMenu(event: ReactMouseEvent<HTMLDivElement>) {
    const terminal = terminalRef.current;
    const surface = surfaceRef.current;
    if (!terminal || !surface) return;
    event.preventDefault();
    const bounds = surface.getBoundingClientRect();
    setMenu({
      x: event.clientX - bounds.left,
      y: event.clientY - bounds.top,
      link: hoveredLinkRef.current,
      selection: terminal.hasSelection(),
    });
  }

  function choose(action: () => void) {
    setMenu(undefined);
    terminalRef.current?.focus();
    action();
  }

  function navigateMenu(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      // The terminal owns Escape everywhere else, so the dialog around it
      // leaves this one to the menu.
      event.preventDefault();
      event.stopPropagation();
      choose(() => undefined);
      return;
    }
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'));
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === "ArrowDown" ? (index + 1) % items.length : event.key === "ArrowUp" ? (index - 1 + items.length) % items.length : event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : undefined;
    if (next !== undefined) {
      event.preventDefault();
      event.stopPropagation();
      items[next]?.focus();
    }
  }

  return (
    // The margin around the text is the terminal's own colour, so the pane
    // reads as one surface rather than a darker screen inside a frame.
    <div className="terminal-surface" ref={surfaceRef} style={{ background: terminalThemes[theme].background }}>
      <div className="terminal-status"><span className={`status-dot ${state === "ready" ? "connected" : state === "opening" ? "connecting" : ""}`} />{deferred && generation === 0 ? text.restored : state === "opening" ? text.opening : state === "ready" ? auth ? text.readyAuth : text.ready(place) : text.exited}{!auth && state === "ready" && <button onClick={() => setSearchOpen((current) => !current)} type="button">{text.find}</button>}{state === "exited" && !auth && <button onClick={() => setGeneration((current) => current + 1)} title={text.restartHint} type="button">{deferred && generation === 0 ? text.start : text.restart}</button>}</div>
      {searchOpen && <form className="terminal-search" onSubmit={(event) => { event.preventDefault(); searchRef.current?.findNext(searchQuery, { incremental: false }); }}><input aria-label={text.search} onChange={(event) => { setSearchQuery(event.target.value); searchRef.current?.findNext(event.target.value, { incremental: true }); }} placeholder={text.searchPlaceholder} value={searchQuery} /><button onClick={() => searchRef.current?.findPrevious(searchQuery)} type="button">↑</button><button type="submit">↓</button><button aria-label={text.closeSearch} onClick={() => setSearchOpen(false)} type="button">×</button></form>}
      <div className="terminal-host" onContextMenu={openMenu} ref={hostRef} />
      {menu && (
        <div aria-label={menuText.label} className="terminal-menu" onKeyDown={navigateMenu} ref={menuRef} role="menu" style={{ left: menu.x, top: menu.y }}>
          {menu.link && (() => {
            const link = menu.link;
            return <>
              <button onClick={() => choose(() => openLink(link))} role="menuitem" type="button"><span>{menuText.openLink}</span></button>
              <button onClick={() => choose(() => copyText(link))} role="menuitem" type="button"><span>{menuText.copyLink}</span></button>
              <div className="terminal-menu-divider" role="separator" />
            </>;
          })()}
          <button aria-keyshortcuts={`${shortcutKey}+C`} disabled={!menu.selection} onClick={() => choose(copySelection)} role="menuitem" type="button"><span>{menuText.copy}</span><kbd aria-hidden="true">{shortcutLabel}C</kbd></button>
          <button aria-keyshortcuts={`${shortcutKey}+V`} disabled={state !== "ready"} onClick={() => choose(pasteClipboard)} role="menuitem" type="button"><span>{menuText.paste}</span><kbd aria-hidden="true">{shortcutLabel}V</kbd></button>
          <button onClick={() => choose(() => terminalRef.current?.selectAll())} role="menuitem" type="button"><span>{menuText.selectAll}</span></button>
        </div>
      )}
    </div>
  );
}
