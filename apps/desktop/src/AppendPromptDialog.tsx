import { useState } from "react";

import type { AgentKind } from "./generated/AgentKind";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";

/** What the service takes for it (`session_tool_restrictions.rs`): at most 16 KiB of UTF-8. */
export const APPEND_PROMPT_MAX_BYTES = 16 * 1024;

/**
 * The Agents whose service takes an appended system prompt as a conversation
 * is created (`session_tool_restrictions.rs`): Claude Code's
 * `--append-system-prompt`, Codex's `developerInstructions`, Antigravity's
 * section after its own system prompt, sent with each of its turns.
 */
export type AppendPromptAgent = "claude" | "codex" | "antigravity";
const APPEND_PROMPT_AGENTS: readonly AppendPromptAgent[] = ["claude", "codex", "antigravity"];
export const takesAppendPrompt = (agent: AgentKind): agent is AppendPromptAgent => (APPEND_PROMPT_AGENTS as readonly AgentKind[]).includes(agent);

/** The row it is in the Agent menu: its first line, cut short. */
export function appendPromptFirstWords(prompt: string): string {
  const line = prompt.trim().split(/\r?\n/, 1)[0];
  return line.length > 28 ? `${line.slice(0, 28)}…` : line;
}

/**
 * Words added after an Agent's own system prompt for a new conversation
 * (takesAppendPrompt): written here, from the panel beside the Agent in the Agent
 * menu, carried by the whole conversation and the ones branched from it, and
 * settled once it starts.
 */
export function AppendPromptDialog({ agent, agentName, initial, onClose, onUse }: {
  agent: AppendPromptAgent;
  agentName: string;
  initial?: string;
  onClose: () => void;
  onUse: (prompt: string) => void;
}) {
  const text = useUiText().workbench;
  const common = useUiText().common;
  const dialogRef = useModalBehavior(true, onClose);
  const [value, setValue] = useState(initial ?? "");
  const tooLong = new TextEncoder().encode(value).length > APPEND_PROMPT_MAX_BYTES;
  const empty = value.trim().length === 0;
  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="append-prompt-title" aria-modal="true" className="approval-dialog append-prompt-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="append-prompt-title">{text.appendPrompt}</h2>
        <p>{text.appendPromptBody(agentName)}</p>
        {agent === "antigravity" && <p>{text.appendPromptSwarm}</p>}
        <textarea aria-label={text.appendPrompt} autoFocus onChange={(event) => setValue(event.target.value)} value={value} />
        {tooLong && <p className="append-prompt-error" role="alert">{text.appendPromptTooLong}</p>}
        <div className="approval-actions">
          <button className="button primary" disabled={empty || tooLong} onClick={() => onUse(value.trim())} type="button">{text.useAppendPrompt}</button>
          <button className="button ghost" onClick={onClose} type="button">{common.cancel}</button>
        </div>
      </div>
    </div>
  );
}
