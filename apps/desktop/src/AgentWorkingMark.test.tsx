import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { AGENT_GLYPHS } from "./agentGlyphs";
import { AgentWorkingMark } from "./AgentWorkingMark";
import css from "./styles.css?raw";

const agents = Object.keys(AGENT_GLYPHS) as (keyof typeof AGENT_GLYPHS)[];

describe("the mark an Agent moves while it works", () => {
  it.each(agents)("%s draws its own mark, whole", (agent) => {
    const html = renderToStaticMarkup(<AgentWorkingMark agent={agent} />);
    expect(html).toContain(`data-agent="${agent}"`);
    expect(html).toContain(`viewBox="${AGENT_GLYPHS[agent].viewBox}"`);
    expect(html.match(/<path /g)).toHaveLength(AGENT_GLYPHS[agent].paths.length);
    // Decoration: the turn's state is said in words beside the Agent's name.
    expect(html).toContain('aria-hidden="true"');
  });

  it("keeps the dots for an Agent it has no mark for, and for none", () => {
    for (const agent of ["some-acp-agent", "constructor", undefined]) {
      const html = renderToStaticMarkup(<AgentWorkingMark agent={agent} />);
      expect(html).toBe('<div class="thinking-row"><span></span><span></span><span></span></div>');
    }
  });

  /**
   * A mark without a motion would stand still under a running turn and read
   * as stuck. An Agent that gets a mark gets a rule here with it.
   */
  it.each(agents)("%s has a motion of its own", (agent) => {
    expect(css).toMatch(new RegExp(`\\.agent-working\\[data-agent="${agent}"\\] (svg|path) \\{ animation: working-`));
  });

  /**
   * The mark is known by its colour as much as by its shape, so it has its
   * avatar's: the rule that gives an avatar its colour names this mark too,
   * which is what keeps the two from drifting, and the colour a person chose
   * for an Agent comes in the same way it reaches the avatar.
   */
  it.each(agents)("%s has the colour of its avatar", (agent) => {
    expect(css).toMatch(new RegExp(`\\n\\.agent-working\\[data-agent="${agent}"\\], \\.agent-avatar-mark\\.${agent} \\{ --agent-color: `));
  });

  it("takes the colour a person gave the Agent over the vendor's", () => {
    const rule = css.match(/\n\.agent-working \{([^}]*)\}/)?.[1] ?? "";
    expect(rule).toContain("color: var(--agent-local-accent, var(--agent-color, var(--accent)));");
    expect(css).toMatch(/\n\.agent-working svg \{[^}]*fill: currentColor;/);
    expect(renderToStaticMarkup(<AgentWorkingMark accent="#4fd1c5" agent="claude" />)).toContain('style="--agent-local-accent:#4fd1c5"');
    expect(renderToStaticMarkup(<AgentWorkingMark agent="claude" />)).not.toContain("style=");
  });

  /**
   * Codex's knot lies on itself every sixth of a turn and Antigravity's star
   * every quarter: their motions end there, so the repeat does not jump. The
   * petals are one per path, lit in order round the ring.
   */
  it("ends each turn where the shape lies on itself", () => {
    expect(css).toMatch(/@keyframes working-notch \{[^}]*\{ rotate: 0deg; \}[^}]*\{ rotate: 60deg; \} \}/);
    expect(css).toMatch(/@keyframes working-twinkle \{ 50% \{ rotate: 45deg;[^}]*\} 100% \{ rotate: 90deg; \} \}/);
    expect(css).toMatch(/@keyframes working-turn \{ to \{ rotate: 360deg; \} \}/);
    const delays = [...css.matchAll(/\.agent-working\[data-agent="muse"\] path:nth-child\((\d)\) \{ animation-delay: ([\d.]+)s; \}/g)].map((match) => [Number(match[1]), Number(match[2])]);
    expect(delays.map(([child]) => child)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(AGENT_GLYPHS.muse.paths).toHaveLength(7);
    for (const [child, delay] of delays) expect(delay).toBeCloseTo((7 - child) * 0.2, 5);
  });

  /** The user asked for the petals' light to go round clockwise. */
  it("lights Muse Code's petals clockwise", () => {
    const delayOf = new Map([...css.matchAll(/\.agent-working\[data-agent="muse"\] path:nth-child\((\d)\) \{ animation-delay: ([\d.]+)s; \}/g)].map((match) => [Number(match[1]), Number(match[2])]));
    const [, , width, height] = AGENT_GLYPHS.muse.viewBox.split(" ").map(Number);
    // Where each petal starts, as an angle on the screen (y grows downwards,
    // so a growing angle turns clockwise), in the order the petals light.
    const angles = AGENT_GLYPHS.muse.paths
      .map((path, index) => {
        const [x, y] = path.match(/-?\d*\.?\d+/g)!.slice(0, 2).map(Number);
        return { delay: delayOf.get(index + 1) ?? 0, angle: Math.atan2(y - height / 2, x - width / 2) * 180 / Math.PI };
      })
      .sort((left, right) => left.delay - right.delay)
      .map((petal) => petal.angle);
    for (let at = 1; at < angles.length; at++) {
      const step = (angles[at] - angles[at - 1] + 360) % 360;
      expect(step).toBeGreaterThan(0);
      expect(step).toBeLessThan(180);
    }
  });
});
