import type { CSSProperties } from "react";

import { AGENT_GLYPHS } from "./agentGlyphs";
import type { AgentKind } from "./generated/AgentKind";

/**
 * What moves under a turn while its Agent works, in the gaps between its
 * steps. It was three dots for every Agent; now it is a set: each Agent's own mark, moving the way its shape suggests.
 *
 * It has the colour of the Agent's avatar: the vendor's, or the one the
 * person chose for that Agent (`accent`). The first draft took the theme's
 * colour instead; in the two neutral themes that made every mark black, and
 * the user, shown both, went with the lead's reading that a mark is known by
 * its colour as much as by its shape -- Claude's own desktop moves its spark
 * in clay.
 *
 * The motion is the stylesheet's (`.agent-working`, one rule per Agent), so
 * the person's motion setting stills it like everything else, and what is
 * left is the mark at rest. An Agent Synchord has no mark for keeps the dots.
 */
export function AgentWorkingMark({ agent, accent }: { agent?: string; accent?: string }) {
  const glyph = agent && Object.hasOwn(AGENT_GLYPHS, agent) ? AGENT_GLYPHS[agent as AgentKind] : undefined;
  if (!glyph) return <div className="thinking-row"><span /><span /><span /></div>;
  return (
    <div className="agent-working" data-agent={agent} style={accent ? { "--agent-local-accent": accent } as CSSProperties : undefined}>
      <svg aria-hidden="true" focusable="false" viewBox={glyph.viewBox}>
        {glyph.paths.map((path, index) => <path d={path} key={index} />)}
      </svg>
    </div>
  );
}
