import { createContext, useContext, type ReactNode } from "react";

import { Icon } from "./Icon";
import type { TeamHead } from "./generated/TeamHead";
import { hydraEntries, membersForParts, partTitle } from "./hydraParts";
import { useUiText } from "./locale";
import { StateMark } from "./stateMarks";
import { HEAD_MARK } from "./teamPresentation";

/**
 * What a transcript knows of the members its conversation started from
 * hydra blocks, for the blocks in its replies.
 */
export interface TeamBlocks {
  heads: readonly TeamHead[];
  /** The turn running now: a part it has begun is being written, not cut off. */
  activeTurnId?: string;
  onOpen?: (sessionId: string) => void;
}

export const TeamBlocksContext = createContext<TeamBlocks | undefined>(undefined);
/** The turn a reply belongs to. */
export const TurnIdContext = createContext<string | undefined>(undefined);

/**
 * A block lead's `hydra` block: each part it asks for, with the
 * member that took it and its state as the reply streams (members start as
 * their parts are written), and the block as written, folded. A block that
 * holds no parts is shown as it is.
 */
export function HydraBlock({ source, fallback }: { source: string; fallback: ReactNode }) {
  const text = useUiText().team;
  const blocks = useContext(TeamBlocksContext);
  const turnId = useContext(TurnIdContext);
  const read = hydraEntries(source);
  const active = turnId !== undefined && blocks?.activeTurnId === turnId;
  if (!read.holdsEntries || (read.entries.length === 0 && !read.unfinished && !active)) return fallback;
  const heads = blocks && turnId ? blocks.heads.filter((head) => head.leadTurnId === turnId) : [];
  const taken = membersForParts(read.entries, heads);
  return <div className="rich-code-block team-block">
    <div className="rich-code-label">{text.blockLabel}</div>
    <ul className="team-block-parts">
      {read.entries.map((part, index) => {
        const head = taken[index];
        const title = part.invalid ? text.blockInvalid : partTitle(part);
        return <li className={head ? `is-${head.status}` : undefined} key={index}>
          <div className="team-block-heading">
            {head
              ? <span className="session-team-mark" title={text.status[head.status]}><StateMark state={HEAD_MARK[head.status]} /></span>
              : <Icon name="team" size={12} />}
            <strong title={title}>{title}</strong>
            <small>{[head?.member ?? part.member ?? part.agent, head && text.status[head.status]].filter(Boolean).join(" · ")}</small>
            {head && blocks?.onOpen && <button className="button ghost compact" onClick={() => blocks.onOpen?.(head.sessionId)} type="button">{text.open}</button>}
          </div>
          {part.brief && <details className="team-block-brief"><summary>{text.brief}</summary><div>{part.brief}</div></details>}
        </li>;
      })}
      {(read.unfinished || (active && read.entries.length === 0)) && <li className="team-block-unfinished">{active ? text.blockWriting : text.blockCutOff}</li>}
    </ul>
    <details className="team-block-source"><summary>{text.blockSource}</summary><pre><code>{source}</code></pre></details>
  </div>;
}
