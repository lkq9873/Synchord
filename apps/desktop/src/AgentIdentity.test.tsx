import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { AgentAvatar, AgentPicker, agentDefaultColors, installable } from "./AgentIdentity";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import baseCss from "./styles.css?raw";

describe("Agent identity", () => {
  it("renders distinct code-native avatars for every discovered agent kind", () => {
    const grok = renderToStaticMarkup(<AgentAvatar agent="grok" />);
    const muse = renderToStaticMarkup(<AgentAvatar agent="muse" />);
    const codex = renderToStaticMarkup(<AgentAvatar agent="codex" />);
    const claude = renderToStaticMarkup(<AgentAvatar agent="claude" />);
    const antigravity = renderToStaticMarkup(<AgentAvatar agent="antigravity" />);

    expect(grok).toContain('data-agent="grok"');
    expect(muse).toContain('data-agent="muse"');
    expect(codex).toContain('data-agent="codex"');
    expect(claude).toContain('data-agent="claude"');
    expect(antigravity).toContain('data-agent="antigravity"');
    expect(grok).not.toBe(muse);
    expect(muse).not.toBe(codex);
    expect(codex).not.toBe(claude);
    expect(claude).not.toBe(antigravity);
  });

  it("shows the selected discovered agent in the custom picker trigger", () => {
    const markup = renderToStaticMarkup(
      <AgentPicker
        agents={[{
          id: "grok",
          name: "Grok Build",
          available: true,
          version: "grok 1.0.5",
          path: "/home/user/.local/bin/grok",
          capabilities: ["streaming_messages"],
          models: ["grok-4.6"],
          reasoningEfforts: ["low", "high"],
        }]}
        disabled={false}
        onSelect={() => undefined}
        selected="grok"
      />,
    );

    expect(markup).toContain("Grok Build");
    expect(markup).toContain("grok 1.0.5");
    expect(markup).not.toContain("<select");
  });

  it("lets an Agent be chosen when what it lacks is installed from Synchord", () => {
    const server = (available: boolean) => ({ id: "antigravity", name: "Antigravity", available, capabilities: [], models: [], reasoningEfforts: [],
      transports: [{ id: "antigravity_server", name: "Antigravity desktop server", available, preferred: true, capabilities: [], models: [], reasoningEfforts: [], description: "" }] }) as AgentDescriptor;
    // Its desktop server is fetched from the Agent updates page.
    expect(installable(server(false))).toBe(true);
    expect(installable(server(true))).toBe(false);
    // Every Agent's own program is installed from there since 2026-10-13,
    // Grok Build's by its own updater. agentd describes Grok Build with no
    // routes, so its one component is its CLI (named `grok_acp` alone until
    // 2026-10-14, which kept a missing one from being offered).
    expect(installable({ id: "grok", name: "Grok Build", available: false, capabilities: [], models: [], reasoningEfforts: [] })).toBe(true);
    expect(installable({ id: "grok", name: "Grok Build", available: true, capabilities: [], models: [], reasoningEfforts: [] })).toBe(false);
  });

  it("renders a local alias avatar without changing stable identity", () => {
    const markup = renderToStaticMarkup(<AgentAvatar agent="codex" label="Work Codex" presentation={{ agent: "codex", alias: "Work Codex", accent: "violet", avatarStyle: "initials" }} />);
    expect(markup).toContain('data-agent="codex"');
    expect(markup).toContain("WC");
    expect(markup).not.toContain("<svg");
  });
});

describe("the official product marks", () => {
  const KINDS = ["grok", "muse", "codex", "claude", "antigravity"] as const;
  const marks = Object.fromEntries(
    KINDS.map((kind) => [kind, renderToStaticMarkup(<AgentAvatar agent={kind} />)]),
  ) as Record<(typeof KINDS)[number], string>;

  /**
   * These are the vendors' own shapes rather than hand-drawn
   * approximations. They are monochrome on purpose: the mark takes its colour
   * from `--agent-color`, which the Settings swatch previews and a skin can
   * override, so a fill baked into a path would be the one thing that ignores
   * both.
   */
  it.each(KINDS)("%s renders one path-based mark", (kind) => {
    expect(marks[kind]).toContain("<svg");
    expect(marks[kind]).toContain("<path");
    expect(marks[kind]).toContain('fill="currentColor"');
  });

  it("bakes no colour into any mark", () => {
    for (const kind of KINDS) {
      expect(marks[kind], `${kind} hard-codes a colour instead of inheriting`).not.toMatch(/(fill|stroke)="#[0-9a-fA-F]/);
      expect(marks[kind]).not.toMatch(/(fill|stroke)="rgb/);
    }
  });

  it("still gives every kind its own shape", () => {
    const shapes = KINDS.map((kind) => marks[kind]);
    expect(new Set(shapes).size).toBe(KINDS.length);
  });

  /**
   * The colours moved to the vendors' own: Grok and Codex in the ink colour
   * (black on light, white on dark, as their vendors show them; plain black
   * vanished on a dark theme), Muse indigo, Claude terracotta, Antigravity
   * blue. Two lists hold them -- this one and the stylesheet -- so this reads
   * the stylesheet rather than trusting them to agree.
   */
  it("matches the stylesheet for every Agent that declares its own colour", () => {
    expect(agentDefaultColors).toEqual({
      grok: "var(--text-primary)",
      codex: "var(--text-primary)",
      muse: "#5b4bff",
      claude: "#d97757",
      antigravity: "#4285f4",
    });
    for (const match of baseCss.matchAll(/\.agent-avatar-mark\.([a-z]+)\s*\{[^}]*--agent-color:\s*([^;}]+?)\s*;/g)) {
      expect(agentDefaultColors[match[1] as keyof typeof agentDefaultColors]).toBe(match[2].toLowerCase());
    }
  });
});
