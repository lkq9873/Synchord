import { describe, expect, it } from "vitest";

import { agentPageGroups, agentPageRows } from "./agentPageRows";
import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionCommandAction } from "./generated/SessionCommandAction";
import { uiTextFor } from "./i18n";

const copy = uiTextFor("en").commandMenu.desktop;
const command = (name: string, action: SessionCommandAction, aliases: string[] = []): SessionCommand => ({ name, description: "", aliases, action });
const kinds = (rows: ReturnType<typeof agentPageRows>) => rows.map((row) => row.kind);

/**
 * An Agent's page is what it offers, never a page written for it: its rows come from the commands its
 * conversations list and from Synchord's own switches for it.
 */
describe("an Agent's settings page", () => {
  it("makes a row of each command that opens a settings page, by the command's own name", () => {
    const rows = agentPageRows("grok", [
      command("settings", { type: "manage_grok_settings" }, ["config", "preferences", "prefs"]),
      command("privacy", { type: "manage_privacy" }),
      command("permissions", { type: "manage_permissions" }),
      command("memory", { type: "manage_memory_files" }),
      command("import-claude", { type: "import_grok_claude" }),
      command("compact", { type: "compact_session" }),
      command("review", { type: "prompt" }),
    ], copy);
    expect(kinds(rows)).toEqual(["own_settings", "privacy", "permissions", "extensions", "memory_files", "import"]);
    expect(rows.map((row) => row.command)).toEqual(["settings", "privacy", "permissions", "extensions", "memory", "import-claude"]);
    // What each reads of the project chosen: its config.toml and extensions where one is, its rules and
    // files only in one, its account and Claude Code's user settings never.
    expect(rows.map((row) => row.folder)).toEqual(["optional", "none", "needed", "optional", "needed", "none"]);
  });

  it("leaves out a command whose page is not drawn yet, and one the Agent says is unavailable", () => {
    const rows = agentPageRows("grok", [
      command("doctor", { type: "manage_grok_maintenance" }),
      command("memory", { type: "unavailable", reason: "Not on this version." }),
    ], copy);
    expect(kinds(rows)).toEqual(["extensions"]);
    expect(kinds(agentPageRows("antigravity", [command("artifact", { type: "review_artifacts" })], copy))).toEqual(["extensions", "agent_browser"]);
  });

  it("reads an Agent's own settings for the project chosen where it resolves them for a folder, else for the Agent alone", () => {
    const antigravity = agentPageRows("antigravity", [command("config", { type: "manage_agent_settings" }), command("permission-rules", { type: "manage_permissions" })], copy);
    expect(antigravity.find((row) => row.kind === "own_settings")).toMatchObject({ command: "config", folder: "none" });
    expect(antigravity.find((row) => row.kind === "permissions")).toMatchObject({ command: "permission-rules", folder: "needed" });
    const claude = agentPageRows("claude", [command("config", { type: "manage_agent_settings" }, ["settings"]), command("memory", { type: "manage_memory_files" }), command("import", { type: "import_claude_setup" })], copy);
    expect(claude.filter((row) => row.open).map((row) => [row.kind, row.folder])).toEqual([["own_settings", "optional"], ["extensions", "optional"], ["memory_files", "needed"], ["import", "needed"], ["purge", "needed"]]);
    const codex = agentPageRows("codex", [command("experimental", { type: "manage_experimental_features" }), command("memories", { type: "manage_memories" }), command("import", { type: "import_setup" })], copy);
    expect(codex.filter((row) => row.open).map((row) => [row.kind, row.folder])).toEqual([["experimental", "none"], ["permissions", "needed"], ["extensions", "optional"], ["memories", "optional"], ["import", "optional"]]);
    expect(agentPageRows("muse", [command("settings", { type: "manage_agent_settings" })], copy)[0]).toMatchObject({ kind: "own_settings", folder: "none" });
  });

  it("gives Synchord's own pages and switches to the Agent they were built for, even before any conversation", () => {
    // Codex's rules page is Synchord's `/rules`; its sandbox and its titles are Synchord's.
    expect(kinds(agentPageRows("codex", undefined, copy))).toEqual(["permissions", "windows_sandbox", "extensions", "conversation_titles"]);
    expect(agentPageRows("codex", undefined, copy)[0]).toMatchObject({ command: "rules", open: "command_rules", folder: "needed" });
    // Muse Code's memory, import and health are Synchord's commands: its AGENTS.md files are a project's,
    // its import is the person's own files, its health reads a project where one is chosen.
    const muse = agentPageRows("muse", undefined, copy);
    expect(kinds(muse)).toEqual(["extensions", "memory_files", "import", "health", "conversation_titles"]);
    expect(muse.map((row) => [row.command, row.folder])).toEqual([["extensions", "optional"], ["memory", "needed"], ["import", "none"], ["doctor", "optional"], [undefined, "none"]]);
    expect(kinds(agentPageRows("claude", undefined, copy))).toEqual(["extensions", "purge", "request_name"]);
  });

  it("names the extensions by a name the Agent does not run itself", () => {
    expect(agentPageRows("claude", [command("mcp", { type: "prompt" })], copy).find((row) => row.kind === "extensions")?.command).toBe("extensions");
    // An Agent that runs `/extensions` too leaves Synchord the next of its names.
    expect(agentPageRows("muse", [command("extensions", { type: "prompt" })], copy).find((row) => row.kind === "extensions")?.command).toBe("mcp");
  });

  it("puts the rows in the skeleton's groups, in order, leaving an empty group out", () => {
    const groups = agentPageGroups(agentPageRows("claude", [command("config", { type: "manage_agent_settings" }), command("import", { type: "import_claude_setup" })], copy));
    expect(groups.map((group) => group.group)).toEqual(["own", "extensions", "import", "data", "synchord"]);
  });
});
