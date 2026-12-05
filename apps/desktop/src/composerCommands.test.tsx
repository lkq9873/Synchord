import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { ComposerCommandMenu } from "./ComposerCommandMenu";
import { composerMenuEntries, type ComposerMenuEntry, composerMenuQuery, type DesktopCommandCopy, entrySummary, filterComposerMenu, goalAction, handledByInterface, requiresArgument, resolveSlashCommand, resolveTypedCommand } from "./composerCommands";
import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionSkill } from "./generated/SessionSkill";
import { uiText } from "./i18n";

const copy: DesktopCommandCopy = uiText.commandMenu.desktop;
const command = (name: string, action: SessionCommand["action"], extra: Partial<SessionCommand> = {}): SessionCommand => ({
  name, description: `${name} description.`, aliases: [], action, ...extra,
});
const skill = (name: string, extra: Partial<SessionSkill> = {}): SessionSkill => ({
  invocation: { reference: { sessionId: "s", id: `id:${name}` }, name, kind: "skill" },
  description: `${name} skill.`, inputHint: null, ...extra,
});
const option = (id: string, values: string[], changeBehavior: SessionConfigOption["changeBehavior"] = "live"): SessionConfigOption => ({
  id, name: id, currentValue: values[0], changeBehavior, choices: values.map((value) => ({ value, name: value })),
});
const names = (entries: ComposerMenuEntry[]) => entries.map((entry) => entry.name);
const byName = (entries: ComposerMenuEntry[], name: string) => entries.find((entry) => entry.name === name);

describe("composer menu entries", () => {
  it("keeps every name the Agent runs and gives Synchord only the rest", () => {
    // Codex: `/status` and `/skills` are its own, so Synchord's account entry
    // steps back to the names Codex does not run.
    const entries = composerMenuEntries({
      agentId: "codex",
      commands: [
        command("status", { type: "show_session_context" }),
        command("skills", { type: "show_skills" }),
        command("mode", { type: "set_config_option", config_id: "mode" }, { inputHint: "<default|plan>" }),
        command("fork", { type: "fork_session" }),
      ],
      configOptions: [option("mode", ["default", "plan"])],
      historyAvailable: true,
      copy,
    });
    expect(byName(entries, "status")?.origin).toBe("agent");
    expect(byName(entries, "account")).toMatchObject({ origin: "synchord", aliases: ["login", "logout"] });
    expect(byName(entries, "extensions")?.aliases).not.toContain("skills");
    expect(byName(entries, "plan")?.action).toEqual({ type: "set_config", configId: "mode", value: "plan" });
    expect(byName(entries, "resume")?.action).toEqual({ type: "open_history" });
    // Forking is the Agent's own operation, listed and resolved like any command.
    expect(byName(entries, "fork")).toMatchObject({ origin: "agent", group: "commands" });
    expect(resolveTypedCommand("/fork", entries)?.entry.command?.action).toEqual({ type: "fork_session" });
  });

  it("replaces an Agent entry Synchord could only refuse with the desktop equivalent", () => {
    const entries = composerMenuEntries({
      agentId: "claude",
      commands: [
        command("clear", { type: "unavailable", reason: "native reset" }, { aliases: ["reset", "new"] }),
        command("rename", { type: "unavailable", reason: "not synchronized" }, { aliases: ["name"] }),
        command("mcp", { type: "unavailable", reason: "use Tools" }),
        command("heapdump", { type: "unavailable", reason: "terminal diagnostics" }),
        command("effort", { type: "set_config_option", config_id: "reasoning_effort" }, { inputHint: "<level>" }),
        command("init", { type: "prompt" }),
        command("audit", { type: "prompt" }),
      ],
      configOptions: [option("permission_mode", ["bypassPermissions", "plan"])],
      skills: [skill("init", { builtin: true }), skill("audit", { builtin: false, invocation: { reference: { sessionId: "s", id: "audit" }, name: "audit", kind: "command_or_skill", source: "project" } })],
      historyAvailable: true,
      copy,
    });
    expect(entries.filter((entry) => entry.origin === "agent" && entry.command && entry.unavailable).map((entry) => entry.name)).toEqual(["heapdump"]);
    expect(byName(entries, "new")).toMatchObject({ origin: "synchord", aliases: ["clear", "reset"] });
    expect(byName(entries, "rename")).toMatchObject({ origin: "synchord", inputHint: "<title>" });
    expect(byName(entries, "extensions")?.aliases).toContain("mcp");
    // A catalog entry that is also a skill is listed once, by its skill identity,
    // grouped by what the Agent reported about it.
    expect(entries.filter((entry) => entry.name === "init")).toEqual([expect.objectContaining({ group: "commands", skill: expect.anything() })]);
    expect(byName(entries, "audit")).toMatchObject({ group: "skills", source: "project" });
    expect(byName(entries, "plan")?.action).toEqual({ type: "set_config", configId: "permission_mode", value: "plan" });
  });

  it("takes Grok Build's /feedback from Grok, which would send it at once, and previews it first", () => {
    const entries = composerMenuEntries({
      agentId: "grok",
      commands: [command("feedback", { type: "prompt" }, { inputHint: "<text>" }), command("compact", { type: "prompt" })],
      configOptions: [],
      historyAvailable: true,
      copy,
    });
    // One /feedback, Synchord's: Grok's own sends its report to xAI the moment it is typed (1.0.89).
    expect(entries.filter((entry) => entry.name === "feedback")).toEqual([expect.objectContaining({ origin: "synchord", action: { type: "grok_feedback" } })]);
    expect(byName(entries, "compact")).toMatchObject({ origin: "agent" });
    expect(resolveTypedCommand("/feedback The diff froze", entries)).toMatchObject({ entry: { action: { type: "grok_feedback" } }, argument: "The diff froze" });
    // Another Agent's /feedback stays its own.
    const codex = composerMenuEntries({ agentId: "codex", commands: [command("feedback", { type: "prompt" })], configOptions: [], historyAvailable: true, copy });
    expect(codex.filter((entry) => entry.name === "feedback")).toEqual([expect.objectContaining({ origin: "agent" })]);
  });

  it("offers mode shortcuts only where the conversation can change the mode live", () => {
    const grok = composerMenuEntries({ agentId: "grok", commands: [], configOptions: [option("permission_mode", ["always-approve", "plan"], "new_session")], historyAvailable: false, copy });
    expect(byName(grok, "plan")).toBeUndefined();
    expect(byName(grok, "resume")).toBeUndefined();
    // `/yolo` is Muse's full access -- no approvals and no sandbox -- not its
    // sandboxed Allow all.
    const muse = composerMenuEntries({ agentId: "muse", commands: [], configOptions: [option("permission_mode", ["full-access", "allowAll", "promptUnmatched"])], historyAvailable: true, copy });
    expect(byName(muse, "yolo")?.action).toEqual({ type: "set_config", configId: "permission_mode", value: "full-access" });
    // Its folders for the conversation, which its MSP lists no command for (review round 14).
    expect(byName(muse, "add-dir")?.action).toEqual({ type: "folders" });
    const olderMuse = composerMenuEntries({ agentId: "muse", commands: [], configOptions: [option("permission_mode", ["allowAll", "promptUnmatched"])], historyAvailable: true, copy });
    expect(byName(olderMuse, "yolo")).toBeUndefined();
    const claude = composerMenuEntries({ agentId: "claude", commands: [], configOptions: [option("permission_mode", ["default", "allowAll"])], historyAvailable: true, copy });
    expect(byName(claude, "yolo")).toBeUndefined();
    // Antigravity's desktop server has the same mode, live between turns;
    // its CLI's word for it is kept, without Muse's own wording.
    const antigravity = composerMenuEntries({ agentId: "antigravity", commands: [], configOptions: [option("permission_mode", ["full-access", "always-approve", "ask"])], historyAvailable: true, copy });
    expect(byName(antigravity, "yolo")?.action).toEqual({ type: "set_config", configId: "permission_mode", value: "full-access" });
    expect(byName(antigravity, "yolo")?.description).toBe(copy.fullAccessPlain);
    expect(byName(antigravity, "plan")).toBeUndefined();
  });
});

describe("filtering and resolution", () => {
  const entries = composerMenuEntries({
    agentId: "grok",
    commands: [
      command("model", { type: "set_config_option", config_id: "model" }, { aliases: ["m"], inputHint: "<model>" }),
      command("always-approve", { type: "unavailable", reason: "launch only" }),
      command("compact", { type: "compact_session" }, { description: "Compress conversation history to save context window" }),
    ],
    configOptions: [],
    skills: [skill("commit"), skill("compare-models")],
    historyAvailable: false,
    copy,
  });

  it("opens for one leading token and closes at the first space", () => {
    expect(composerMenuQuery("/")).toEqual({ marker: "/", text: "" });
    expect(composerMenuQuery("/Mo")).toEqual({ marker: "/", text: "mo" });
    expect(composerMenuQuery("$au")).toEqual({ marker: "$", text: "au" });
    expect(composerMenuQuery("/model x")).toBeUndefined();
    expect(composerMenuQuery("see /model")).toBeUndefined();
  });

  it("orders commands before skills, closest match first and unavailable last", () => {
    expect(names(filterComposerMenu(entries, { marker: "/", text: "com" }))).toEqual(["compact", "commit", "compare-models"]);
    // An alias counts as much as a name: `/m` is Grok's own alias for model.
    expect(names(filterComposerMenu(entries, { marker: "/", text: "m" })).slice(0, 2)).toEqual(["model", "extensions"]);
    const all = filterComposerMenu(entries, { marker: "/", text: "" });
    const commands = all.filter((entry) => entry.group === "commands");
    expect(commands.at(-1)?.name).toBe("always-approve");
    expect(all.findIndex((entry) => entry.group === "skills")).toBe(commands.length);
    // `$` is a skill marker, and a one-letter query does not search prose.
    expect(names(filterComposerMenu(entries, { marker: "$", text: "" }))).toEqual(["commit", "compare-models"]);
    expect(names(filterComposerMenu(entries, { marker: "/", text: "w" }))).toEqual(["new", "always-approve"]);
    expect(names(filterComposerMenu(entries, { marker: "/", text: "window" }))).toEqual(["compact"]);
  });

  it("resolves typed commands by name or alias, never a skill", () => {
    expect(resolveTypedCommand("/M grok-4.5", entries)).toMatchObject({ entry: { name: "model" }, argument: "grok-4.5" });
    expect(resolveTypedCommand("/title Release notes", entries)).toMatchObject({ entry: { name: "rename" }, argument: "Release notes" });
    expect(resolveTypedCommand("/commit", entries)).toBeUndefined();
    expect(resolveTypedCommand("/missing", entries)).toBeUndefined();
    const native = [command("model", { type: "set_config_option", config_id: "model" }, { aliases: ["m"] })];
    expect(resolveSlashCommand("/m grok-4.5", native)).toEqual({ command: native[0], argument: "grok-4.5" });
    expect(resolveSlashCommand("/missing", native)).toBeUndefined();
  });

  it("summarizes to a sentence and knows when a value is required", () => {
    expect(entrySummary("Run a prompt on an interval (e.g. /loop 5m /foo). Omit the interval to self-pace.")).toBe("Run a prompt on an interval (e.g. /loop 5m /foo).");
    expect(entrySummary("打开工具与扩展。然后管理")).toBe("打开工具与扩展。");
    expect(entrySummary("x".repeat(200))).toHaveLength(140);
    expect(requiresArgument("<model>")).toBe(true);
    expect(requiresArgument("<optional custom summarization instructions>")).toBe(false);
    expect(requiresArgument("[instructions]")).toBe(false);
    expect(requiresArgument(undefined)).toBe(false);
  });
});

describe("/goal", () => {
  it("reads Codex's control words and takes anything else as the objective", () => {
    expect(goalAction("")).toBeUndefined();
    expect(goalAction("   ")).toBeUndefined();
    expect(goalAction("pause")).toEqual({ type: "pause" });
    expect(goalAction(" Resume ")).toEqual({ type: "resume" });
    expect(goalAction("CLEAR")).toEqual({ type: "clear" });
    expect(goalAction("  pause the release until QA signs off ")).toEqual({ type: "set", objective: "pause the release until QA signs off" });
    // `edit` changes the goal in place; alone it says nothing to change it to.
    expect(goalAction("edit  Ship the parser, tests included ")).toEqual({ type: "edit", objective: "Ship the parser, tests included" });
    expect(goalAction("Edit")).toBeUndefined();
    expect(goalAction("editorial pass on the docs")).toEqual({ type: "set", objective: "editorial pass on the docs" });
  });
});

describe("ComposerCommandMenu", () => {
  it("keeps rows to a name and a sentence and puts the rest in one detail pane", () => {
    const entries: ComposerMenuEntry[] = [
      { key: "a", group: "commands", origin: "agent", name: "always-approve", aliases: [], description: "Toggle always-approve mode.", unavailable: "Chosen when the session starts." , command: command("always-approve", { type: "unavailable", reason: "Chosen when the session starts." }) },
      { key: "b", group: "commands", origin: "synchord", name: "extensions", aliases: ["mcp", "plugins"], description: "Open Tools & extensions.", action: { type: "open_extensions" } },
      { key: "c", group: "skills", origin: "agent", name: "commit", aliases: [], description: "Write a commit. Follows the repository's conventions and signs off.", source: "project · .grok/skills/commit", skill: skill("commit") },
    ];
    const markup = renderToStaticMarkup(<ComposerCommandMenu agentName="Grok Build" entries={entries} query="" activeKey="c" listId="menu" onActivate={() => undefined} onChoose={() => undefined} />);
    expect(markup).toContain("Commands</span><small>2</small>");
    expect(markup).toContain("Skills</span><small>1</small>");
    // The unavailable reason is not repeated on its row.
    expect(markup.match(/Chosen when the session starts/g)).toBeNull();
    expect(markup).toContain('aria-selected="true"');
    expect(markup).toContain("Write a commit. Follows the repository&#x27;s conventions and signs off.");
    expect(markup).toContain("project · .grok/skills/commit");
    const unavailable = renderToStaticMarkup(<ComposerCommandMenu agentName="Grok Build" entries={entries} query="mc" activeKey="a" listId="menu" onActivate={() => undefined} onChoose={() => undefined} />);
    expect(unavailable.match(/Chosen when the session starts/g)).toHaveLength(1);
    expect(unavailable).toContain("<small>/mcp</small>");
  });

  it("says when skills are still being read or could not be read", () => {
    const reading = renderToStaticMarkup(<ComposerCommandMenu agentName="Codex" entries={[]} query="" listId="menu" skills={{ loading: true, refresh: () => undefined }} onActivate={() => undefined} onChoose={() => undefined} />);
    expect(reading).toContain("Reading skills…");
    expect(reading).not.toContain("No command or skill matches.");
    const failed = renderToStaticMarkup(<ComposerCommandMenu agentName="Codex" entries={[]} query="" listId="menu" skills={{ loading: false, error: "denied", refresh: () => undefined }} onActivate={() => undefined} onChoose={() => undefined} />);
    expect(failed).toContain("Could not read skills.");
    expect(failed).toContain("Retry");
  });
});

// A command the service offers ahead of its page is neither listed nor resolved.
it("leaves out the commands whose page the interface has not drawn yet", () => {
  expect(handledByInterface("antigravity", { type: "review_artifacts" })).toBe(false);
  expect(handledByInterface("grok", { type: "manage_grok_maintenance" })).toBe(false);
  // /cd and /pwd have theirs.
  expect(handledByInterface("codex", { type: "change_directory" })).toBe(true);
  expect(handledByInterface("claude", { type: "show_working_directory" })).toBe(true);
  // Claude Code's /import has its preview.
  expect(handledByInterface("claude", { type: "import_claude_setup" })).toBe(true);
  // Grok Build's settings page is drawn, for Grok Build alone.
  expect(handledByInterface("grok", { type: "manage_grok_settings" })).toBe(true);
  expect(handledByInterface("muse", { type: "manage_grok_settings" })).toBe(false);
  expect(handledByInterface("grok", { type: "import_grok_claude" })).toBe(true);
  expect(handledByInterface("claude", { type: "import_grok_claude" })).toBe(false);
  // Settings and rules where their pages exist, not another Agent's page elsewhere.
  expect(handledByInterface("claude", { type: "manage_agent_settings" })).toBe(true);
  expect(handledByInterface("muse", { type: "manage_agent_settings" })).toBe(true);
  expect(handledByInterface("antigravity", { type: "manage_agent_settings" })).toBe(true);
  expect(handledByInterface("claude", { type: "manage_permissions" })).toBe(true);
  // Antigravity's and Grok Build's rules have their pages too; Muse Code's has none.
  expect(handledByInterface("antigravity", { type: "manage_permissions" })).toBe(true);
  expect(handledByInterface("grok", { type: "manage_permissions" })).toBe(true);
  expect(handledByInterface("muse", { type: "manage_permissions" })).toBe(false);
  expect(handledByInterface("antigravity", { type: "prompt" })).toBe(true);
  expect(handledByInterface("codex", { type: "add_directory" })).toBe(true);
});

// Codex's own /permissions chooses who approves, so its rules page is Synchord's /rules.
it("offers Codex's command rules as /rules, beside its own /permissions, and no other Agent's", () => {
  const permissions: SessionCommand = { name: "permissions", description: "Choose who approves Codex's actions", aliases: ["approvals"], action: { type: "set_config_option", config_id: "permission_mode" } };
  const codex = composerMenuEntries({ agentId: "codex", commands: [permissions], configOptions: [], historyAvailable: false, copy });
  expect(codex.find((entry) => entry.name === "rules")?.action).toEqual({ type: "command_rules" });
  expect(codex.find((entry) => entry.name === "permissions")?.command?.action.type).toBe("set_config_option");
  const claude = composerMenuEntries({ agentId: "claude", commands: [], configOptions: [], historyAvailable: false, copy });
  expect(claude.some((entry) => entry.name === "rules")).toBe(false);
});
