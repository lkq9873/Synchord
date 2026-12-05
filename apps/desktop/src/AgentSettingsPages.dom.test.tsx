// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ComponentProps } from "react";

vi.mock("./rpc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./rpc")>()),
  windowsToolSetting: vi.fn(async () => ({ available: false, enabled: false })),
  windowBehavior: vi.fn(async () => ({ available: false, closeToTray: false })),
  agentBrowserSetting: vi.fn(async () => ({ available: false, visible: false })),
  agentdServices: vi.fn(async () => ({ dual: false, services: [] })),
  callAgentd: vi.fn(async () => ({})),
  listenAgentdNotifications: vi.fn(async () => () => undefined),
}));

import { AgentSettingsDialog } from "./AgentSettingsDialog";
import { callAgentd } from "./rpc";
import { rememberAgentCommands, rememberedAgentCommands } from "./agentCommandMemory";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionCommandAction } from "./generated/SessionCommandAction";

afterEach(cleanup);
beforeEach(() => localStorage.clear());

const agent = (id: AgentDescriptor["id"], name: string): AgentDescriptor => ({ id, name, available: true, version: "1.0.0", path: `/usr/bin/${id}`, capabilities: [], models: [], reasoningEfforts: [], transports: [] });
const command = (name: string, type: SessionCommandAction["type"], aliases: string[] = []): SessionCommand => ({ name, description: "", aliases, action: { type } as SessionCommandAction });
const CLAUDE = [command("config", "manage_agent_settings", ["settings"]), command("permissions", "manage_permissions", ["allowed-tools"]), command("memory", "manage_memory_files"), command("import", "import_claude_setup"), command("review", "prompt")];
const PROJECTS = [
  { workspaceRoot: "root-shop", workspacePath: "/home/u/shop", lastOpenedAtUnixMs: 2 },
  { workspaceRoot: "root-blog", workspacePath: "/home/u/blog", lastOpenedAtUnixMs: 5 },
];
const IN_SHOP = { agent: "claude" as const, workspaceRoot: "root-shop", workspacePath: "/home/u/shop", commands: CLAUDE };

function show(props: Partial<ComponentProps<typeof AgentSettingsDialog>> = {}) {
  const onOpen = vi.fn();
  const onStatus = vi.fn();
  render(<AgentSettingsDialog
    agents={[agent("claude", "Claude Code"), agent("codex", "Codex"), agent("grok", "Grok Build")]}
    connection="connected"
    desktop={DEFAULT_DESKTOP_SETTINGS}
    onClose={() => undefined}
    onOpenAgentSetting={onOpen}
    onOpenStatusPage={onStatus}
    onUpdateSettings={async () => undefined}
    projects={PROJECTS}
    settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["claude", "codex", "grok"] }}
    {...props}
  />);
  return { onOpen, onStatus };
}
// Agent's pages are folded while another section is open: choosing Agent opens them first.
const page = (name: string) => {
  if (!screen.queryByRole("group", { name: "Agents" })) fireEvent.click(screen.getByRole("tab", { name: "Agents" }));
  fireEvent.click(within(screen.getByRole("group", { name: "Agents" })).getByRole("tab", { name }));
};
const row = (kind: string) => document.querySelector(`.agent-page-row[data-kind="${kind}"]`) as HTMLElement;
const open = (kind: string) => within(row(kind)).getByRole("button", { name: "Open" }) as HTMLButtonElement;
const text = (element: Element | null) => element?.textContent?.trim() ?? "";

describe("Settings → Agent, a page an Agent", () => {
  it("lists All Agents and each Agent under Agent in the order chosen, a hidden one dimmed and its page saying so", () => {
    show({ settings: { hiddenBuiltinAgents: ["grok"], builtinAgentOrder: ["codex", "claude", "grok"] } });
    // Folded while another section is open; choosing Agent opens it on All Agents.
    expect(screen.queryByRole("group", { name: "Agents" })).toBeNull();
    const parent = screen.getByRole("tab", { name: "Agents" });
    expect(parent.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(parent);
    expect(parent.getAttribute("aria-expanded")).toBe("true");
    const sub = screen.getByRole("group", { name: "Agents" });
    expect(within(sub).getByRole("tab", { name: "All Agents" }).getAttribute("aria-selected")).toBe("true");
    expect(within(sub).getAllByRole("tab").map(text)).toEqual(["All Agents", "Codex", "Claude Code", "Grok Build"]);
    expect(within(sub).getByRole("tab", { name: "Grok Build" }).classList.contains("is-hidden")).toBe(true);
    page("Grok Build");
    expect(text(screen.getByRole("heading", { level: 2 }))).toBe("Grok Build");
    expect(text(document.querySelector(".agent-page-note"))).toContain("Hidden: left out of new conversations");
    // Showing and hiding is All Agents' alone: the note leads there.
    fireEvent.click(within(document.querySelector(".agent-page-note") as HTMLElement).getByRole("button", { name: "All Agents" }));
    expect(text(screen.getByRole("heading", { level: 2 }))).toBe("All Agents");
    expect(document.querySelectorAll(".builtin-agent-row")).toHaveLength(3);
  });

  it("builds a page from what the open conversation lists, in the skeleton's order, its command beside each row", () => {
    const { onOpen } = show({ conversation: IN_SHOP });
    page("Claude Code");
    // Its own sections first; those the project reaches, in the skeleton's order, together in the block under the project line.
    expect([...document.querySelectorAll(".agent-page-group > h4")].map(text))
      .toEqual(["What Synchord does for it", "Its own settings", "Permissions and sandbox", "Extensions", "Memory and instructions", "Import from another Agent", "Records"]);
    const block = document.querySelector(".agent-page-project-block") as HTMLElement;
    expect([...block.querySelectorAll(".agent-page-group > h4")].map(text))
      .toEqual(["Its own settings", "Permissions and sandbox", "Extensions", "Memory and instructions", "Import from another Agent", "Records"]);
    expect(block.firstElementChild?.classList.contains("agent-page-project")).toBe(true);
    expect(["own_settings", "permissions", "extensions", "memory_files", "import"].map((kind) => text(row(kind).querySelector(".agent-page-command"))))
      .toEqual(["/config", "/permissions", "/extensions", "/memory", "/import"]);
    expect(row("own_settings").querySelector(".agent-page-command")?.getAttribute("title")).toBe("/config in a conversation opens the same page");
    // The project of the open conversation, to begin with, at the head of the block it reaches.
    expect((screen.getByRole("combobox", { name: "By project" }) as HTMLSelectElement).value).toBe("root-shop");
    expect(text(document.querySelector(".agent-page-project small"))).toBe("These read and write what is in the chosen project.");
    fireEvent.click(open("own_settings"));
    expect(onOpen).toHaveBeenLastCalledWith("claude", "manage_agent_settings", "/home/u/shop");
    fireEvent.click(open("permissions"));
    expect(onOpen).toHaveBeenLastCalledWith("claude", "manage_permissions", "/home/u/shop");
    fireEvent.click(open("purge"));
    expect(onOpen).toHaveBeenLastCalledWith("claude", "claude_purge", "/home/u/shop");
  });

  it("opens every row with no conversation open, for the project used last", () => {
    rememberAgentCommands("claude", CLAUDE);
    const { onOpen } = show();
    page("Claude Code");
    expect((screen.getByRole("combobox", { name: "By project" }) as HTMLSelectElement).value).toBe("root-blog");
    for (const [kind, open_] of [["own_settings", "manage_agent_settings"], ["memory_files", "manage_memory_files"], ["import", "import_claude_setup"], ["permissions", "manage_permissions"]]) {
      expect(row(kind).classList.contains("is-unavailable"), kind).toBe(false);
      expect(row(kind).querySelector(".agent-page-row-why"), kind).toBeNull();
      fireEvent.click(open(kind));
      expect(onOpen).toHaveBeenLastCalledWith("claude", open_, "/home/u/blog");
    }
  });

  it("reads the project chosen, not the open conversation's", () => {
    const { onOpen } = show({ conversation: IN_SHOP });
    page("Claude Code");
    fireEvent.change(screen.getByRole("combobox", { name: "By project" }), { target: { value: "root-blog" } });
    fireEvent.click(open("own_settings"));
    expect(onOpen).toHaveBeenLastCalledWith("claude", "manage_agent_settings", "/home/u/blog");
    // Another Agent's page opens alike while this conversation is Claude Code's.
    rememberAgentCommands("grok", [command("privacy", "manage_privacy"), command("memory", "manage_memory_files")]);
    cleanup();
    const again = show({ conversation: IN_SHOP });
    page("Grok Build");
    fireEvent.click(open("privacy"));
    expect(again.onOpen).toHaveBeenLastCalledWith("grok", "manage_privacy", "/home/u/shop");
    expect(open("memory_files").disabled).toBe(false);
  });

  it("greys only what needs a project while there is none, and says so in place", () => {
    rememberAgentCommands("claude", CLAUDE);
    const { onOpen } = show({ projects: [] });
    page("Claude Code");
    expect(text(document.querySelector(".agent-page-project"))).toContain("No project yet");
    for (const kind of ["memory_files", "import", "permissions", "purge"]) {
      expect(open(kind).disabled, kind).toBe(true);
      expect(text(row(kind).querySelector(".agent-page-row-why")), kind).toBe("Add a project first.");
    }
    // Its settings without a project are the person's own file; its extensions, its own.
    for (const kind of ["own_settings", "extensions"]) expect(open(kind).disabled, kind).toBe(false);
    fireEvent.click(open("own_settings"));
    expect(onOpen).toHaveBeenLastCalledWith("claude", "manage_agent_settings", undefined);
  });

  it("says where an Agent's own rows come from where its service cannot list them and none of its conversations has been open", async () => {
    show();
    page("Grok Build");
    // A service from before `agent.commands` answers nothing of the kind.
    expect(await screen.findByText(/once a Grok Build conversation has been open/)).toBeTruthy();
    expect([...document.querySelectorAll(".agent-page-group > h4")].map(text)).toEqual(["Extensions"]);
  });

  it("draws an Agent's rows from what its service lists, none of its conversations ever open, for the project chosen", async () => {
    const asked: unknown[] = [];
    vi.mocked(callAgentd).mockImplementation(async (method: string, params?: unknown) => {
      if (method !== "agent.commands") return {};
      asked.push(params);
      const { agent: id, workspacePath } = params as { agent: string; workspacePath?: string };
      if (id === "grok") return { agent: id, commands: [command("settings", "manage_grok_settings"), command("privacy", "manage_privacy"), command("import-claude", "import_grok_claude")], incomplete: "Grok Build names its skills and workflows only to one of its conversations." };
      // Claude Code's own are named per folder: the blog has an import, the shop none.
      return { agent: id, workspacePath, commands: workspacePath === "/home/u/blog" ? CLAUDE : CLAUDE.filter((each) => each.name !== "import") };
    });
    try {
      show();
      page("Grok Build");
      await waitFor(() => expect(row("privacy")).toBeTruthy());
      expect(screen.queryByText(/once a Grok Build conversation has been open/)).toBeNull();
      expect(["own_settings", "privacy", "import"].every((kind) => !open(kind).disabled)).toBe(true);
      // Asked in the project chosen, the latest one opened, which takes the call to its side.
      expect(asked).toContainEqual({ agent: "grok", workspacePath: "/home/u/blog" });
      page("Claude Code");
      await waitFor(() => expect(row("import")).toBeTruthy());
      fireEvent.change(screen.getByLabelText("By project"), { target: { value: "root-shop" } });
      await waitFor(() => expect(row("import")).toBeNull());
      expect(asked).toContainEqual({ agent: "claude", workspacePath: "/home/u/shop" });
      expect(row("own_settings")).toBeTruthy();
    } finally {
      vi.mocked(callAgentd).mockImplementation(async () => ({}));
    }
  });

  it("keeps the account and the version to a line each, leading to the corner menu's pages", () => {
    const { onStatus } = show({ health: [{ id: "claude", available: true, auth: "signed_in", subscription: "Claude Max", quotas: [{ label: "Five hour", usedPercent: 32 }], detail: "", actions: [] }] });
    page("Claude Code");
    const account = text(document.querySelector(".agent-page-account span"));
    expect(account).toContain("Claude Max");
    expect(account).toContain("Signed in");
    expect(account).toContain("32% used");
    expect(text(document.querySelector(".agent-page-id small"))).toBe("Version 1.0.0 · /usr/bin/claude");
    fireEvent.click(screen.getByRole("button", { name: "Usage and accounts" }));
    expect(onStatus).toHaveBeenLastCalledWith("usage");
    fireEvent.click(screen.getByRole("button", { name: "Agent updates" }));
    expect(onStatus).toHaveBeenLastCalledWith("updates");
    cleanup();
    show();
    page("Codex");
    expect(text(document.querySelector(".agent-page-account span"))).toBe("Not read yet");
  });

  it("greys Codex's Windows sandbox where the Agents run in WSL, and says why", () => {
    show();
    page("Codex");
    expect(row("windows_sandbox").classList.contains("is-unavailable")).toBe(true);
    expect(text(row("windows_sandbox").querySelector(".agent-page-row-why"))).toBe("Used only where the Agents run on Windows.");
    // Codex's rules are Synchord's /rules, read without a conversation.
    expect(open("permissions").disabled).toBe(false);
    expect(text(row("permissions").querySelector(".agent-page-command"))).toBe("/rules");
  });

  it("puts finding the Agents again in All Agents, where it is said when it cannot run", () => {
    const rescan = vi.fn();
    show({ initialSection: "agents", onRescan: rescan });
    fireEvent.click(within(row("rescan")).getByRole("button", { name: "Rescan" }));
    expect(rescan).toHaveBeenCalledOnce();
    cleanup();
    show({ connection: "disconnected", initialSection: "agents" });
    expect(text(row("rescan").querySelector(".agent-page-row-why"))).toBe("Connect to the service first.");
  });
});

describe("the commands kept for an Agent's page", () => {
  it("keeps what a conversation lists, an empty list leaving the last, and reads nothing from a spoiled record", () => {
    rememberAgentCommands("grok", [command("privacy", "manage_privacy")]);
    rememberAgentCommands("grok", []);
    expect(rememberedAgentCommands().grok?.map((each) => each.name)).toEqual(["privacy"]);
    localStorage.setItem("synchord.agentCommands.v1", "{not json");
    expect(rememberedAgentCommands()).toEqual({});
    localStorage.setItem("synchord.agentCommands.v1", JSON.stringify({ grok: [{ name: "x" }, { name: "memory", aliases: [], action: { type: "manage_memory_files" } }] }));
    expect(rememberedAgentCommands().grok?.map((each) => each.name)).toEqual(["memory"]);
  });
});
