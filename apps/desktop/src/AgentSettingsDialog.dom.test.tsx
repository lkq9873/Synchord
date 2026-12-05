// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./localBackground", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./localBackground")>()),
  readBackgroundSource: vi.fn(async () => ({ mimeType: "image/webp" as const, width: 1600, height: 1600, dataUrl: "data:image/webp;base64,AA" })),
  writeLocalBackground: vi.fn(() => true),
  readLocalBackground: vi.fn(() => undefined),
}));

const host = vi.hoisted(() => ({
  setting: { available: false, enabled: false }, set: vi.fn(),
  window: { available: false, closeToTray: false }, setWindow: vi.fn(),
  browser: { available: false, visible: false }, setBrowser: vi.fn(),
}));
vi.mock("./rpc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./rpc")>()),
  windowsToolSetting: vi.fn(async () => host.setting),
  setWindowsToolEnabled: host.set,
  windowBehavior: vi.fn(async () => host.window),
  setWindowBehavior: host.setWindow,
  agentBrowserSetting: vi.fn(async () => host.browser),
  setAgentBrowserVisible: host.setBrowser,
}));

import { AgentSettingsDialog } from "./AgentSettingsDialog";
import { writeLocalBackground } from "./localBackground";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";

afterEach(cleanup);

// Those who change during a long task show that form too, by a switch.
describe("the companion picker's two forms", () => {
  const art = () => document.querySelector<HTMLImageElement>(".pet-stage-art img")!.getAttribute("src") ?? "";
  const open = () => render(<AgentSettingsDialog
    agents={[]}
    desktop={{ ...DEFAULT_DESKTOP_SETTINGS, companionPet: "claude" }}
    initialSection="companion"
    onClose={() => undefined}
    onUpdateSettings={async () => undefined}
    settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
  />);

  it("opens on her everyday form and switches to the one she changes into", () => {
    open();
    const forms = screen.getByRole("group", { name: "Look" });
    expect(art()).toContain("claude.webp");
    expect(within(forms).getByRole("button", { name: "Everyday" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(forms).getByRole("button", { name: "Focused" }));
    expect(art()).toContain("claude-agent.webp");
    expect(within(forms).getByRole("button", { name: "Focused" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(forms).getByRole("button", { name: "Everyday" }));
    expect(art()).toContain("claude.webp");
  });

  it("starts each companion on her everyday form, Synchord-chan's too since she has a focused one", () => {
    open();
    fireEvent.click(within(screen.getByRole("group", { name: "Look" })).getByRole("button", { name: "Focused" }));
    fireEvent.click(screen.getByRole("button", { name: /GPT-chan/ }));
    expect(art()).toContain("gpt.webp");
    fireEvent.click(screen.getByRole("button", { name: /Synchord-chan/ }));
    expect(art()).toContain("synchord.webp");
    expect(within(screen.getByRole("group", { name: "Look" })).getByRole("button", { name: "Everyday" }).getAttribute("aria-pressed")).toBe("true");
  });
});

const agent = (id: AgentDescriptor["id"], name: string): AgentDescriptor => ({
  id, name, available: true, capabilities: [], models: [], reasoningEfforts: [], transports: [],
});

function openAgents(onUpdateSettings = vi.fn(async () => undefined), onDesktopChange = vi.fn()) {
  render(<AgentSettingsDialog
    agents={[agent("codex", "Codex"), agent("claude", "Claude Code"), agent("grok", "Grok Build")]}
    connection="connected"
    desktop={{ ...DEFAULT_DESKTOP_SETTINGS, agentPresentation: [{ agent: "codex", alias: "", accent: "violet", avatarStyle: "glyph" }] }}
    onClose={() => undefined}
    onDesktopChange={onDesktopChange}
    onUpdateSettings={onUpdateSettings}
    settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "grok"] }}
  />);
  fireEvent.click(screen.getByRole("tab", { name: "Agents" }));
  return { onUpdateSettings, onDesktopChange };
}

function orderFrom(onUpdateSettings: ReturnType<typeof vi.fn>): string[] {
  const [settings] = onUpdateSettings.mock.calls.at(-1) ?? [];
  return (settings as { builtinAgentOrder: string[] } | undefined)?.builtinAgentOrder ?? [];
}

describe("reordering built-in Agents", () => {
  /**
   * Reported from use, with a screenshot: the arrow pair was clumsy and the row
   * "looks bad". Dragging replaced it -- but drag alone would have removed the
   * only pointer-free way to reorder, so the grip answers the arrow keys too.
   * That is the half a screenshot cannot show and a test has to hold.
   */
  it("reorders from the keyboard, without a pointer", () => {
    const { onUpdateSettings } = openAgents();
    const grip = screen.getByRole("button", { name: "Reorder Claude Code" });
    expect(grip).toHaveProperty("tabIndex", 0);

    fireEvent.keyDown(grip, { key: "ArrowUp" });
    // Sliced: `normalizeBuiltinOrder` appends every built-in the stored order
    // does not name, so the tail is the full catalogue rather than these three.
    expect(orderFrom(onUpdateSettings).slice(0, 3)).toEqual(["claude", "codex", "grok"]);
  });

  /**
   * Found while proving the drag works in a real browser: `draggable` follows
   * `connection`, so an offline grip is inert -- and it went on showing "Drag
   * to reorder, or focus and use the arrow keys", which is not true of it.
   */
  it("says why it is inert instead of promising a drag it cannot do", () => {
    render(<AgentSettingsDialog
      agents={[agent("codex", "Codex")]}
      connection="disconnected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["codex"] }}
    />);
    fireEvent.click(screen.getByRole("tab", { name: "Agents" }));
    const grip = screen.getByRole("button", { name: "Reorder Codex" });
    expect(grip.getAttribute("title")).toBe("Connect to the service to change the order");
    expect(grip.getAttribute("aria-disabled")).toBe("true");
    expect(grip).toHaveProperty("tabIndex", -1);
    expect(grip.closest(".builtin-agent-row")?.getAttribute("draggable")).toBe("false");
  });

  it("reorders by dropping one row onto another", () => {
    const { onUpdateSettings } = openAgents();
    const rows = document.querySelectorAll(".builtin-agent-row");
    const data = new Map<string, string>();
    const dataTransfer = {
      effectAllowed: "",
      setData: (type: string, value: string) => data.set(type, value),
      getData: (type: string) => data.get(type) ?? "",
    };

    fireEvent.dragStart(rows[0], { dataTransfer });
    fireEvent.drop(rows[2], { dataTransfer });
    // Moved to the position rather than swapped with whatever sat there: a swap
    // would have given ["grok", "claude", "codex"].
    expect(orderFrom(onUpdateSettings).slice(0, 3)).toEqual(["claude", "grok", "codex"]);
  });

  it("does not write a settings document for a drop on itself", () => {
    const { onUpdateSettings } = openAgents();
    const rows = document.querySelectorAll(".builtin-agent-row");
    const data = new Map<string, string>();
    const dataTransfer = {
      effectAllowed: "",
      setData: (type: string, value: string) => data.set(type, value),
      getData: (type: string) => data.get(type) ?? "",
    };
    fireEvent.dragStart(rows[1], { dataTransfer });
    fireEvent.drop(rows[1], { dataTransfer });
    expect(onUpdateSettings).not.toHaveBeenCalled();
  });

  it("edits an Agent's look under its row: colours and avatars shown as what they are", () => {
    const { onDesktopChange } = openAgents();
    // Collapsed, the rows carry no selects at all.
    expect(document.querySelector(".builtin-agent-row select")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Customize Codex" }));
    expect(screen.getByRole("button", { name: "Done Codex" })).toHaveProperty("ariaExpanded", "true");
    // One Agent at a time.
    expect(document.querySelectorAll(".agent-look-editor")).toHaveLength(1);
    const colors = screen.getByRole("radiogroup", { name: "Color" });
    const violet = within(colors).getByRole("radio", { name: "Violet" }) as HTMLElement;
    expect(violet.getAttribute("aria-checked")).toBe("true");
    expect(violet.style.getPropertyValue("--swatch")).toBe("#b795f5");
    fireEvent.click(within(colors).getByRole("radio", { name: "Blue" }));
    expect(onDesktopChange.mock.calls.at(-1)?.[0].agentPresentation).toContainEqual({ agent: "codex", alias: "", accent: "blue", avatarStyle: "glyph" });
    const avatars = screen.getByRole("radiogroup", { name: "Avatar" });
    expect(within(avatars).getByRole("radio", { name: "Product icon" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(within(avatars).getByRole("radio", { name: "Initials" }));
    expect(onDesktopChange.mock.calls.at(-1)?.[0].agentPresentation).toContainEqual({ agent: "codex", alias: "", accent: "violet", avatarStyle: "initials" });
    // Without a picture yet, the picture choice asks for one first.
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(() => undefined);
    fireEvent.click(within(avatars).getByRole("radio", { name: "Picture…" }));
    expect(click).toHaveBeenCalledOnce();
    click.mockRestore();
    expect(screen.queryByRole("button", { name: "Remove picture" })).toBeNull();
  });

  it("leaves no arrow buttons behind beside the grip", () => {
    openAgents();
    const arrows = [...document.querySelectorAll(".builtin-agent-row button")]
      .filter((button) => ["↑", "↓"].includes(button.textContent?.trim() ?? ""));
    expect(arrows).toHaveLength(0);
  });
});

describe("choosing a workbench background", () => {
  /**
   * Reported from use: "some pictures look bad as a background". They looked
   * bad because the workbench paints with `background-size: cover` and
   * `background-position: center`, so a wide window showed the middle band of
   * the picture and nothing could move it. Choosing a file now opens the crop
   * first; what this holds is that it is not stored before the user has said
   * which region they meant.
   */
  it("asks for the region before storing anything", async () => {
    render(<AgentSettingsDialog
      agents={[]}
      connection="connected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    fireEvent.click(screen.getByRole("tab", { name: "Appearance" }));
    const input = document.querySelector<HTMLInputElement>('input[type="file"][accept*="image/png"]');
    expect(input).not.toBeNull();

    const file = new File([Uint8Array.of(0x52, 0x49, 0x46, 0x46)], "wide.webp", { type: "image/webp" });
    Object.defineProperty(input!, "files", { value: [file] });
    fireEvent.change(input!);

    const heading = await screen.findByRole("heading", { name: "Choose the background region" });
    const crop = heading.closest(".avatar-crop-dialog")!;
    expect(crop).not.toBeNull();
    expect(vi.mocked(writeLocalBackground)).not.toHaveBeenCalled();
    // Round for an avatar would hide the very edges this dialog exists to place.
    expect(crop.querySelector("canvas.crop-rect")).not.toBeNull();
  });
});

/**
 * The Windows tool's switch, only where it exists.
 * It and Antigravity's browser are under Agents since 2026-10-14, as what
 * Synchord does for them; closing to the tray stays in General.
 */
describe("the Windows tool's switch", () => {
  function openSection(name: "General" | "Agents") {
    render(<AgentSettingsDialog
      agents={[]}
      connection="connected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    fireEvent.click(screen.getByRole("tab", { name }));
  }

  it("is not shown where the desktop cannot offer the tool", async () => {
    host.setting = { available: false, enabled: false };
    openSection("Agents");
    await Promise.resolve();
    expect(screen.queryByRole("checkbox", { name: "Let Agents use other apps' windows" })).toBeNull();
  });

  it("switches the tool off through the host and shows what the host kept", async () => {
    host.setting = { available: true, enabled: true };
    host.set.mockResolvedValue({ available: true, enabled: false });
    openSection("Agents");
    const box = await screen.findByRole("checkbox", { name: "Let Agents use other apps' windows" }) as HTMLInputElement;
    expect(box.checked).toBe(true);
    fireEvent.click(box);
    expect(host.set).toHaveBeenCalledWith(false);
    await vi.waitFor(() => expect(box.checked).toBe(false));
  });

  // As Claude's desktop does. Minimizing stays on the
  // taskbar, closing leaves Synchord running behind its icon in the
  // notification area, and only that icon's menu quits.
  it("keeps running when the window is closed where the desktop offers it, and says so", async () => {
    host.window = { available: true, closeToTray: true };
    host.setWindow.mockResolvedValue({ available: true, closeToTray: false });
    openSection("General");
    const box = await screen.findByRole("checkbox", { name: "Keep running when the window is closed" }) as HTMLInputElement;
    expect(box.checked).toBe(true);
    fireEvent.click(box);
    expect(host.setWindow).toHaveBeenCalledWith({ closeToTray: false });
    await vi.waitFor(() => expect(box.checked).toBe(false));
    cleanup();
    host.window = { available: false, closeToTray: false };
    openSection("General");
    await Promise.resolve();
    expect(screen.queryByRole("checkbox", { name: "Keep running when the window is closed" })).toBeNull();
  });

  // Antigravity's browser is headless by default, with
  // a switch to show its window. On Antigravity's page since 2026-11-24: it
  // is Antigravity's alone; greyed, with why, where the host found no browser.
  it("shows Antigravity's browser window only when switched on, through the host", async () => {
    const onAntigravity = () => {
      render(<AgentSettingsDialog
        agents={[{ id: "antigravity", name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [], transports: [] }]}
        connection="connected"
        desktop={DEFAULT_DESKTOP_SETTINGS}
        onClose={() => undefined}
        onUpdateSettings={async () => undefined}
        settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["antigravity"] }}
      />);
      // Agent's pages are folded while General is open: Agent first.
      fireEvent.click(screen.getByRole("tab", { name: "Agents" }));
      fireEvent.click(screen.getByRole("tab", { name: "Antigravity" }));
    };
    host.browser = { available: true, visible: false };
    host.setBrowser.mockResolvedValue({ available: true, visible: true });
    onAntigravity();
    const box = await screen.findByRole("checkbox", { name: "Show Antigravity's browser window" }) as HTMLInputElement;
    await vi.waitFor(() => expect(box.disabled).toBe(false));
    expect(box.checked).toBe(false);
    // One line, the rest behind its (i).
    expect(screen.getByText(/so you can watch it or sign in for it/)).toBeTruthy();
    expect(screen.queryByText(/runs hidden by default/)).toBeNull();
    fireEvent.click(within(box.closest(".agent-page-row") as HTMLElement).getByRole("button", { name: "More about this" }));
    expect(screen.getByRole("note").textContent).toMatch(/runs hidden by default/);
    fireEvent.click(box);
    expect(host.setBrowser).toHaveBeenCalledWith(true);
    await vi.waitFor(() => expect(box.checked).toBe(true));
    cleanup();
    host.browser = { available: false, visible: false };
    onAntigravity();
    const grey = screen.getByRole("checkbox", { name: "Show Antigravity's browser window" }) as HTMLInputElement;
    await vi.waitFor(() => expect(grey.closest(".agent-page-row")?.textContent).toContain("No Edge or Chrome was found on this computer."));
    expect(grey.disabled).toBe(true);
  });
});

// The button sits in the Typography card, so it puts back the fonts alone
// (it once reset the Interface card's choices too, named "Reset appearance").
// A switch for others who rely on hooks, off unless chosen.
describe("the repositories' Git hooks", () => {
  it("runs them only once switched on, and says where they run", async () => {
    const onUpdateSettings = vi.fn(async () => undefined);
    const settings = { hiddenBuiltinAgents: [], builtinAgentOrder: [] };
    const { rerender } = render(<AgentSettingsDialog
      agents={[]}
      connection="connected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      onClose={() => undefined}
      onUpdateSettings={onUpdateSettings}
      settings={settings}
    />);
    fireEvent.click(screen.getByRole("tab", { name: "General" }));
    const box = screen.getByRole("checkbox", { name: "Run the repository's Git hooks" }) as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(screen.getByText(/outside every Agent's sandbox/)).toBeTruthy();
    fireEvent.click(box);
    expect(onUpdateSettings).toHaveBeenCalledWith({ ...settings, runRepositoryHooks: true });
    rerender(<AgentSettingsDialog
      agents={[]}
      connection="disconnected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      onClose={() => undefined}
      onUpdateSettings={onUpdateSettings}
      settings={{ ...settings, runRepositoryHooks: true }}
    />);
    const kept = screen.getByRole("checkbox", { name: "Run the repository's Git hooks" }) as HTMLInputElement;
    expect(kept.checked).toBe(true);
    expect(kept.disabled).toBe(true);
  });
});

describe("resetting the fonts", () => {
  it("puts back the fonts and leaves the Interface card's choices", () => {
    const changed = vi.fn();
    render(<AgentSettingsDialog
      agents={[]}
      connection="connected"
      desktop={{ ...DEFAULT_DESKTOP_SETTINGS, appearance: { ...DEFAULT_DESKTOP_SETTINGS.appearance, uiFontSize: 16, codeFontFamily: "consolas", motion: "reduce", transcriptView: "verbose", pointerCursor: false } }}
      initialSection="appearance"
      onClose={() => undefined}
      onDesktopChange={changed}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    fireEvent.click(screen.getByRole("button", { name: "Reset fonts" }));
    expect(changed).toHaveBeenCalledTimes(1);
    const { appearance } = changed.mock.calls[0][0];
    expect(appearance).toMatchObject({ uiFontSize: 13, codeFontFamily: "system_mono", motion: "reduce", transcriptView: "verbose", pointerCursor: false });
  });
});

// A select among selects (the one switch in the Interface card,
// then named Display, sat out of line with them).
describe("the cursor on controls", () => {
  it("is chosen like its neighbours, the hand or the arrow", () => {
    const changed = vi.fn();
    render(<AgentSettingsDialog
      agents={[]}
      connection="connected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="appearance"
      onClose={() => undefined}
      onDesktopChange={changed}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    expect(screen.queryByRole("checkbox", { name: /cursor/i })).toBeNull();
    const cursor = screen.getByRole("combobox", { name: "Cursor on controls" }) as HTMLSelectElement;
    expect(cursor.value).toBe("hand");
    expect([...cursor.options].map((option) => option.textContent)).toEqual(["Hand", "Arrow"]);
    fireEvent.change(cursor, { target: { value: "arrow" } });
    expect(changed.mock.calls.at(-1)?.[0].appearance.pointerCursor).toBe(false);
  });
});

describe("keyboard shortcuts", () => {
  /**
   * Reported from use: the list read "New session · Sessions" and
   * "Mod+Comma" in a Chinese window.
   */
  // What is held while connected says so, rather than being left grey.
  it("says the service's fields wait for a disconnect while connected", () => {
    const view = (connection: "connected" | "disconnected") => <AgentSettingsDialog
      agents={[]}
      connection={connection}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="connection"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />;
    const { rerender } = render(view("connected"));
    expect(screen.getByText("Disconnect first to change these: the service in use keeps them until then.")).toBeTruthy();
    rerender(view("disconnected"));
    expect(screen.queryByText("Disconnect first to change these: the service in use keeps them until then.")).toBeNull();
  });

  it("names shortcuts in the reader's language and shows keys as a keyboard does", () => {
    render(<AgentSettingsDialog
      agents={[]}
      connection="connected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="shortcuts"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    expect(screen.getByRole("heading", { name: "Window" })).toBeTruthy();
    expect((screen.getByLabelText("Open Settings shortcut") as HTMLInputElement).value).toBe("Ctrl+,");
    expect((screen.getByLabelText("Show or hide the terminal shortcut") as HTMLInputElement).value).toBe("Ctrl+`");
    // The names the rest of the app uses, not the command ids' wording.
    expect(screen.getByLabelText("New conversation shortcut")).toBeTruthy();
    expect(screen.queryByText("Toggle right dock")).toBeNull();
  });
});
