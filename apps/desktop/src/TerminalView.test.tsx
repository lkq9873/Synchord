// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { callAgentd, listenAgentdNotifications } from "./rpc";
import { TerminalView, terminalClipboardChord } from "./TerminalView";

interface LinkHandler {
  activate: (event: MouseEvent, uri: string) => void;
  hover?: (event: MouseEvent, uri: string) => void;
  leave?: (event: MouseEvent, uri: string) => void;
}

const xterm = vi.hoisted(() => ({
  terminals: [] as Array<{
    options: { linkHandler?: LinkHandler; disableStdin?: boolean };
    selection: string;
    pasted: string[];
    keyHandler?: (event: KeyboardEvent) => boolean;
  }>,
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    options: Record<string, unknown>;
    cols = 80;
    rows = 24;
    selection = "";
    pasted: string[] = [];
    keyHandler?: (event: KeyboardEvent) => boolean;
    constructor(options: Record<string, unknown>) {
      this.options = { ...options };
      xterm.terminals.push(this as never);
    }
    loadAddon() {}
    open(host: HTMLElement) {
      const element = document.createElement("div");
      element.className = "xterm";
      host.appendChild(element);
    }
    attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean) {
      this.keyHandler = handler;
    }
    registerLinkProvider() { return { dispose() {} }; }
    hasSelection() { return this.selection !== ""; }
    getSelection() { return this.selection; }
    clearSelection() { this.selection = ""; }
    selectAll() { this.selection = "everything"; }
    paste(text: string) { this.pasted.push(text); }
    focus() {}
    write() {}
    writeln() {}
    onData() { return { dispose() {} }; }
    dispose() {}
  },
}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-search", () => ({ SearchAddon: class { findNext() {} findPrevious() {} } }));
vi.mock("./rpc", () => ({ callAgentd: vi.fn(), listenAgentdNotifications: vi.fn() }));

const signIn = "https://claude.com/cai/oauth/authorize?code=true&client_id=fixture";
const clipboard = { writeText: vi.fn(), readText: vi.fn() };

beforeEach(() => {
  xterm.terminals.length = 0;
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: clipboard });
  clipboard.writeText.mockResolvedValue(undefined);
  clipboard.readText.mockResolvedValue("");
  vi.mocked(listenAgentdNotifications).mockResolvedValue(() => undefined);
  vi.mocked(callAgentd).mockImplementation((async (method: string) =>
    method === "terminal.open" ? { terminalId: "terminal", title: "bash" } : {}) as typeof callAgentd);
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

async function openTerminal(onError = vi.fn()) {
  const view = render(<TerminalView active onError={onError} place="WSL" sessionId={"session" as never} theme="dark" />);
  await screen.findByText("WSL terminal");
  return { view, terminal: xterm.terminals[0], host: view.container.querySelector(".terminal-host")!, onError };
}

function key(init: KeyboardEventInit) {
  return new KeyboardEvent("keydown", { cancelable: true, ...init });
}

describe("terminal links and clipboard", () => {
  it("opens a link on a plain left click only, never on a right-click or after a drag", async () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    const { terminal } = await openTerminal();
    const { activate } = terminal.options.linkHandler!;

    activate(new MouseEvent("mouseup", { button: 2 }), signIn);
    terminal.selection = "claude.com/cai";
    activate(new MouseEvent("mouseup", { button: 0 }), signIn);
    expect(open).not.toHaveBeenCalled();

    terminal.selection = "";
    activate(new MouseEvent("mouseup", { button: 0 }), signIn);
    expect(open).toHaveBeenCalledWith(signIn, "_blank", "noopener,noreferrer");
  });

  it("copies a selection with Ctrl+C, leaves an unselected Ctrl+C to the program and pastes with Ctrl+V", async () => {
    const { terminal } = await openTerminal();
    const handle = terminal.keyHandler!;

    expect(handle(key({ key: "c", ctrlKey: true }))).toBe(true);
    terminal.selection = "Paste code here";
    const copy = key({ key: "c", ctrlKey: true });
    expect(handle(copy)).toBe(false);
    expect(copy.defaultPrevented).toBe(true);
    expect(clipboard.writeText).toHaveBeenCalledWith("Paste code here");
    expect(terminal.selection).toBe("");

    // Not ^V: the browser's own paste reaches xterm, which brackets it.
    const paste = key({ key: "v", ctrlKey: true });
    expect(handle(paste)).toBe(false);
    expect(paste.defaultPrevented).toBe(false);
  });

  it("offers the link under the pointer and the clipboard from its right-click menu", async () => {
    const { terminal, host } = await openTerminal();
    terminal.options.linkHandler!.hover!(new MouseEvent("mousemove"), signIn);

    fireEvent.contextMenu(host, { clientX: 20, clientY: 30 });
    expect(screen.getByRole("menuitem", { name: "Copy" }).hasAttribute("disabled")).toBe(true);
    await act(async () => { fireEvent.click(screen.getByRole("menuitem", { name: "Copy link" })); });
    expect(clipboard.writeText).toHaveBeenCalledWith(signIn);
    expect(screen.queryByRole("menu")).toBeNull();

    clipboard.readText.mockResolvedValue("sign-in-code#state");
    terminal.options.linkHandler!.leave!(new MouseEvent("mouseleave"), signIn);
    fireEvent.contextMenu(host);
    expect(screen.queryByRole("menuitem", { name: "Open link" })).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole("menuitem", { name: "Paste" })); });
    expect(terminal.pasted).toEqual(["sign-in-code#state"]);
  });

  it("says so when the clipboard cannot be read, and closes its menu with Escape", async () => {
    const { host, onError } = await openTerminal();
    clipboard.readText.mockRejectedValue(new Error("denied"));
    fireEvent.contextMenu(host);
    await act(async () => { fireEvent.click(screen.getByRole("menuitem", { name: "Paste" })); });
    expect(onError).toHaveBeenCalledWith(new Error("Synchord could not read the clipboard."));

    fireEvent.contextMenu(host);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("reads chords as a terminal user expects", () => {
    expect(terminalClipboardChord({ altKey: false, ctrlKey: true, metaKey: false, shiftKey: true, key: "C" }, false)).toBe("copy");
    expect(terminalClipboardChord({ altKey: false, ctrlKey: true, metaKey: false, shiftKey: true, key: "V" }, false)).toBe("paste");
    // AltGr arrives as Ctrl+Alt and types characters on many layouts.
    expect(terminalClipboardChord({ altKey: true, ctrlKey: true, metaKey: false, shiftKey: false, key: "v" }, false)).toBeUndefined();
    expect(terminalClipboardChord({ altKey: false, ctrlKey: true, metaKey: false, shiftKey: false, key: "d" }, true)).toBeUndefined();
  });
});

// Where its shell runs, beside it: Windows itself, WSL, or nothing to say on a
// desktop with one place.
describe("the terminal's place", () => {
  it("names Windows or WSL where the desktop has both, and only the terminal elsewhere", async () => {
    render(<TerminalView active onError={vi.fn()} place="Windows" sessionId={"session" as never} theme="dark" />);
    expect(await screen.findByText("Windows terminal")).toBeTruthy();
    cleanup();
    render(<TerminalView active onError={vi.fn()} sessionId={"session" as never} theme="dark" />);
    expect(await screen.findByText("Terminal")).toBeTruthy();
  });
});
