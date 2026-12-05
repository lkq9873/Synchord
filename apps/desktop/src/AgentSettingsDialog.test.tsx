import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { AgentSettingsDialog, SETTINGS_SECTIONS } from "./AgentSettingsDialog";
import { COMPANION_PROFILES } from "./companionProfiles";
import { CHANGE_AFTER_MS } from "./companionReactions";
import { COMPANION_PICKER_IDS, DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";

describe("AgentSettingsDialog", () => {
  it("makes built-in visibility semantics explicit without install claims", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[{ id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [], transports: [] }]}
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["codex"] }}
    />);
    expect(html).toContain("nothing is uninstalled or deleted");
    // The Agent store and My Agents were removed on 2026-09-23; versions,
    // accounts and allowance moved to the Agent status page.
    expect(html).not.toContain("Agent Store");
    expect(html).not.toContain("My Agents");
  });

  /**
   * Reported from use: the dialog opened on Appearance while the nav listed
   * General first. Two places decided one thing and an earlier change moved only one of
   * them. The list is the single source now, so this asserts the rule rather
   * than the current name -- reordering the nav moves the landing section with
   * it, which is the behaviour that was missing.
   */
  it("opens on whatever the nav lists first", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[]}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    // The landing section's own body, not its nav label: every label is present
    // on every section, so containing one would prove nothing.
    const bodies: Record<string, string> = {
      general: "Agent commands, model names and paths stay as they are",
      appearance: "Applies at once, and changes no Agent or conversation",
      agents: "nothing is uninstalled or deleted",
      companion: "pet-picker",
      connection: "Service in WSL",
      phone: "over your own Tailscale network",
      shortcuts: "Click a shortcut, then press the new keys",
    };
    expect(html).toContain(bodies[SETTINGS_SECTIONS[0]]);
    for (const section of SETTINGS_SECTIONS.slice(1)) {
      expect(html, `${section} renders while ${SETTINGS_SECTIONS[0]} is the landing section`).not.toContain(bodies[section]);
    }
  });

  it("renders offline-capable Appearance preferences", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[]}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="appearance"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    expect(html).toContain("Appearance");
    expect(html).toContain("Follow system");
    expect(html).toContain("Interface font");
    expect(html).toContain("Shortcuts");
    expect(html).toContain("Color themes");
    expect(html).toContain("Color mode");
    // Language is not an appearance preference and moved to General, along with
    // the attention sound that had been filed under Companion. What is asserted
    // is the section body, not the nav label -- "General" is in the tab strip on
    // every section, so containing it would prove nothing.
    expect(html).not.toContain("Agent commands, model names and paths stay as they are");
    // The companion moved to its own section, so Appearance must NOT hold it any
    // more -- it was the largest card in the longest section and configures a
    // separate window rather than how the workbench looks.
    expect(html).not.toContain("Choose a companion");
    // Its tab is still offered from here, which is what makes the move a move
    // rather than a removal.
    expect(html).toContain("Companion");
  });

  /**
   * Settings opened on its second entry, General, under
   * a Profile entry that the avatar menu also led to. The profile is
   * General's first card now, and the nav has no entry of its own for it.
   */
  it("opens on the profile, as General's first card", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[]}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
      systemName="ada"
    />);
    expect(SETTINGS_SECTIONS[0]).toBe("general");
    expect(SETTINGS_SECTIONS).not.toContain("profile");
    expect(html).not.toMatch(/role="tab"[^>]*>Profile</);
    const body = html.slice(html.indexOf("settings-dialog-body"));
    expect(body.indexOf("Upload a picture")).toBeGreaterThan(0);
    expect(body.indexOf("Upload a picture")).toBeLessThan(body.indexOf("Agent commands, model names and paths stay as they are"));
    expect(body).toContain("Shown in the sidebar and in the start page");
  });

  it("puts language and notifications in General, where they are what the section is about", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[]}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="general"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    expect(html).toContain("Agent commands, model names and paths stay as they are");
    // The attention sound fires on approvals and errors whether or not the pet
    // is shown, so Companion was the one section where nobody would look.
    expect(html).toContain("Attention sound");
    expect(html).toContain("Approval and error");
    // The companion itself did not come along.
    expect(html).not.toContain("pet-picker");
    // What Synchord does for the Agents is under Agents since 2026-10-14.
    expect(html).not.toContain("Conversation titles");
  });

  /**
   * Agent heads a page an Agent, and All Agents
   * keeps what is every Agent's -- the order, whether each is offered, how it
   * looks -- in that one place. What Synchord does for one Agent (titles for
   * Codex and Muse Code, Claude Code's name) moved to that Agent's page.
   */
  it("keeps the order, visibility and looks on All Agents, and each Agent's own on its page", () => {
    const agents: AgentDescriptor[] = [
      { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [], transports: [] },
      { id: "muse", name: "Muse Code", available: true, capabilities: [], models: [], reasoningEfforts: [], transports: [] },
    ];
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={agents}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="agents"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "muse"] }}
    />);
    expect(html).toContain(">All Agents</h2>");
    const order = html.indexOf(">Order and visibility</h3>");
    expect(order).toBeGreaterThan(0);
    expect(html.indexOf("nothing is uninstalled or deleted")).toBeGreaterThan(order);
    expect(html).not.toContain(">Features</h3>");
    expect(html).not.toContain("Title a new Codex conversation after its first turn");
    // Under Agent in the nav: All Agents, then each Agent in the order chosen.
    const nav = html.slice(html.indexOf("settings-nav-sub"), html.indexOf("settings-content"));
    expect(nav.indexOf("All Agents")).toBeLessThan(nav.indexOf("Codex"));
    expect(nav.indexOf("Codex")).toBeLessThan(nav.indexOf("Muse Code"));
    const codex = renderToStaticMarkup(<AgentSettingsDialog
      agents={agents}
      connection="connected"
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialAgentPage="codex"
      initialSection="agents"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "muse"] }}
    />);
    expect(codex).toContain(">Codex</h2>");
    expect(codex).toContain(">What Synchord does for it</h4>");
    expect(codex).toContain("Title a new Codex conversation after its first turn");
    expect(codex).not.toContain("Title a new Muse Code conversation after its first turn");
    expect(codex).not.toContain("Order and visibility");
  });

  it("names each Agent by its product name, its look one button away", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[{ id: "claude", name: "Claude Code", available: true, capabilities: [], models: [], reasoningEfforts: [], transports: [] }]}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="agents"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["claude"] }}
    />);
    // Reported from use: every Agent carried three full-width
    // selects, and a second list of every Agent below chose the avatar image.
    const order = html.slice(html.indexOf(">Order and visibility</h3>"), html.indexOf(">When an Agent is missing</h3>"));
    expect(order).toContain("Customize");
    expect(html).not.toContain("avatar-settings-list");
    expect(order).not.toContain("<select");
    expect(html).toContain("Claude Code");
    expect(html).not.toContain(">claude<");
  });

  it("puts the companion in its own section, reachable and complete", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[]}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="companion"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
    />);
    expect(html).toContain("Desktop companion");
    // Named, never "it" nor "her" (the characters
    // are female, and no pronoun at all reads right).
    expect(html).toContain("simple approvals and a quick reply can be done right on the companion");
    expect(html).toContain("What the companion does");
    // Its switches: what it may do, say and how it moves.
    expect(html).toContain("Approve simple requests and reply from the companion");
    expect(html).toContain("Walk a little along the bottom of the screen when left alone");
    // Everyone's bust in a row, the chosen one below, large, with who she is.
    expect(html).toContain("pet-picker");
    expect(html).toContain("pet-stage");
    const synchord = COMPANION_PROFILES.find((profile) => profile.id === "synchord")!;
    expect(html).toContain("Synchord-chan");
    // The same facts for each, beside her picture:
    // whose she is, how she is obtained, and what a long task does, now the
    // long-task row of her actions table.
    expect(html).toContain(synchord.line.en);
    // Synchord's own, not "official": a personal project.
    expect(synchord.line["zh-Hans"]).not.toContain("官方");
    expect(synchord.line.ja).not.toContain("公式");
    expect(html).toContain(synchord.longTask.en);
    expect(html).toContain("Built-in and ready to use without downloading.");
    // Every one 娘, -chan, ちゃん; the five say in every language
    // that they are not their makers'; every one says when she changes.
    for (const profile of COMPANION_PROFILES) {
      expect(profile.name["zh-Hans"]).toMatch(/ 娘$/);
      expect(profile.name.en).toMatch(/-chan$/);
      expect(profile.name.ja).toMatch(/ちゃん$/);
      expect(profile.longTask.en).toContain("~2 mins");
      if (profile.id === "synchord") continue;
      expect(profile.line.en).toContain("Unofficial and unaffiliated");
      expect(profile.line["zh-Hans"]).toContain("非官方");
      expect(profile.line.ja).toContain("非公式");
    }
    expect(CHANGE_AFTER_MS).toBe(2 * 60_000);
    // What she does, a row each: when each plays, the long task's her own.
    for (const name of ["Idle", "Thinking", "Working", "Approval", "Done", "Error", "Long task", "Dozing"]) expect(html).toContain(`<span class="pet-move-name">${name}</span>`);
    expect(html).toContain("No input for 10 mins (2 mins from midnight to 6:00)");
    // The one worn says so under her bust and beside her name.
    expect(html).toContain('class="pet-thumb-status is-strong">In use</span>');
    expect(html).toContain('class="pet-tag">In use</span>');
    expect(html).not.toContain("pet-stage-says");
    expect(html).not.toContain("pet-stage-role");
    expect(html.match(/class="pet-thumb[ "]/g)).toHaveLength(COMPANION_PICKER_IDS.length);
    for (const profile of COMPANION_PROFILES) expect(html).toContain(profile.name.en);
    // A character whose clips are still being made is shown, not chosen
    // (none since Claude's came on 2026-11-10).
    expect(html.match(/Being made/g) ?? []).toHaveLength(COMPANION_PROFILES.filter((profile) => !profile.pet).length);
    // The custom companion was removed: no cell of hers, no import.
    expect(html).not.toContain("Custom companion");
    expect(html).not.toContain('type="file"');
    expect(html).toContain("Drag an avatar to change the order.");
    // Retired: not offered.
    expect(html).not.toContain("Delphine");
    expect(html).not.toContain("Neo Battle Mage");
  });

  it("shows probed WSL distros and an honest missing-agentd status", () => {
    const html = renderToStaticMarkup(<AgentSettingsDialog
      agents={[]}
      desktop={DEFAULT_DESKTOP_SETTINGS}
      initialSection="connection"
      onClose={() => undefined}
      onUpdateSettings={async () => undefined}
      settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: [] }}
      wslHost={{
        hostKind: "wsl", presence: "available",
        distros: [
          { name: "Ubuntu", state: "running", version: 2, default: true },
          { name: "Debian", state: "stopped", version: 2, default: false },
        ],
        defaultDistro: "Ubuntu",
        selectedDistro: "Ubuntu",
        selectedDistroFound: true,
        agentd: { status: "missing" },
        embedded: { available: true, version: "0.1.0", matchesInstalled: false },
      }}
    />);
    expect(html).toContain("Service in WSL");
    expect(html).toContain("Ubuntu (running, default, WSL 2)");
    expect(html).toContain("Debian (stopped, WSL 2)");
    expect(html).toContain("agentd was not found");
    expect(html).toContain("Refresh WSL status");
    expect(html).toContain("Connect through WSL");
    expect(html).toContain("Install bundled agentd");
  });
});

describe("AgentSettingsDialog shell choice", () => {
  const base = {
    agents: [],
    desktop: DEFAULT_DESKTOP_SETTINGS,
    initialSection: "appearance" as const,
    onClose: () => undefined,
    onUpdateSettings: async () => undefined,
    settings: { hiddenBuiltinAgents: [], builtinAgentOrder: [] },
  };

  it("no longer offers a shell to choose", () => {
    // The redesign stopped being an experiment, so Appearance stopped
    // carrying a switch between two of them. Asserted rather than deleted --
    // the three tests here previously checked the control renders, reflects
    // the stored choice, and disappears without a handler, and a reader
    // finding none of them should see why.
    const html = renderToStaticMarkup(<AgentSettingsDialog {...base} />);
    expect(html).not.toContain("Workbench layout");
    expect(html).not.toContain("Redesign (preview)");
    // The rest of Appearance is untouched, so this cannot pass by rendering
    // nothing at all.
    expect(html).toContain("Color mode");
  });
});

describe("an Agent that was not found says why", () => {
  /**
   * `Not found` named neither what was looked for, nor where, nor how to fix
   * it. When a Codex reinstall landed outside `agentd`'s non-login `PATH`, the
   * diagnosis had to be written by hand. Every other failure in this
   * product carries a title and an action.
   */
  const missing = {
    id: "codex", name: "Codex", available: false, capabilities: [], models: [],
    reasoningEfforts: [], transports: [],
    discovery: {
      command: "codex",
      pathOverride: "SYNCHORD_CODEX_PATH",
      searchedPath: ["/usr/local/bin", "/usr/bin", "/bin"],
    },
  } as unknown as AgentDescriptor;

  const render = (agents: AgentDescriptor[]) => renderToStaticMarkup(<AgentSettingsDialog
    agents={agents}
    desktop={DEFAULT_DESKTOP_SETTINGS}
    initialSection="agents"
    onClose={() => undefined}
    onUpdateSettings={async () => undefined}
    settings={{ hiddenBuiltinAgents: [], builtinAgentOrder: ["codex"] }}
  />);

  it("names the executable, the search, and the way out", () => {
    const html = render([missing]);
    expect(html).toContain("Not found");
    expect(html).toContain("codex");
    expect(html).toContain("SYNCHORD_CODEX_PATH");
    // The count rather than the paths: a real PATH is thirty entries long and
    // the row is a row.
    expect(html).toContain("3 PATH entries");
  });

  it("says nothing extra about an Agent that was found", () => {
    const present = { ...missing, available: true, version: "1.0", discovery: undefined } as unknown as AgentDescriptor;
    const html = render([present]);
    expect(html).not.toContain("SYNCHORD_CODEX_PATH");
    expect(html).not.toContain("agent-row-diagnosis");
  });
});
