import { useCallback, useEffect, useState } from "react";

import type { ReadSessionMemoryResponse } from "./generated/ReadSessionMemoryResponse";
import type { SessionMemory } from "./generated/SessionMemory";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { RichMessage } from "./RichMessage";
import { callAgentd } from "./rpc";

/**
 * The memory a conversation uses (on
 * Codex's `thread/memory/read`; `session.memory.read`):
 * the summary its Agent chose for it, read fresh each time this opens and
 * never kept. Only for a conversation running or resumed: the read never
 * starts one. A conversation without a summary and an Agent that cannot say
 * are told apart, each in the Agent's own reason.
 */
export function SessionMemoryDialog({ sessionId, agentName, onClose }: { sessionId: string; agentName: string; onClose: () => void }) {
  const text = useUiText().sessionMemory;
  const dialogRef = useModalBehavior(true, onClose);
  const [memory, setMemory] = useState<SessionMemory>();
  const [failure, setFailure] = useState<string>();
  const [reading, setReading] = useState(true);
  const read = useCallback(async () => {
    setReading(true);
    setFailure(undefined);
    try {
      setMemory((await callAgentd<ReadSessionMemoryResponse>("session.memory.read", { sessionId })).memory);
    } catch (cause) {
      setMemory(undefined);
      setFailure(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setReading(false);
    }
  }, [sessionId]);
  useEffect(() => { void read(); }, [read]);

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="session-memory-title" aria-modal="true" className="rewind-dialog memories-dialog session-memory-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="session-memory-title">{text.title}</h2>
        {reading && !memory && !failure && <p className="rewind-note">{text.reading}</p>}
        {memory?.status === "available" && <>
          <p className="rewind-note">{text.note(agentName)}</p>
          <div className="session-memory-summary"><RichMessage onOpenReference={() => undefined} workspacePath="">{memory.summary}</RichMessage></div>
        </>}
        {memory?.status === "empty" && <p className="session-memory-state">{text.empty(agentName)}<small>{memory.reason}</small></p>}
        {memory?.status === "unsupported" && <p className="session-memory-state">{text.unsupported(agentName)}<small>{memory.reason}</small></p>}
        {failure && <p role="alert">{text.failed(failure)}</p>}
        <div className="rewind-actions">
          <button className="button ghost" disabled={reading} onClick={() => void read()} type="button">{text.readAgain}</button>
          <button className="button primary" onClick={onClose} type="button">{text.close}</button>
        </div>
      </div>
    </div>
  );
}
