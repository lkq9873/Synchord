/**
 * The two IPC channels the host uses, and the envelope on them.
 *
 * Commands answer with a result object rather than rejecting, because
 * `ipcRenderer.invoke` decorates a thrown error with its own prefix, and the
 * workbench parses connect failures out of the error text. A wrapped message
 * turns "agentd was not found in this WSL distro. Check the path or install a
 * matching agentd into ~/.local/bin." into a generic spawn failure, which is
 * exactly the sentence the user needed.
 */
export const HOST_COMMAND_CHANNEL = "synchord:command";
export const HOST_EVENT_CHANNEL = "synchord:event";

export interface HostCommandRequest {
  command: string;
  payload: unknown;
}

export interface HostEventMessage {
  event: string;
  payload: unknown;
}

/**
 * A command's answer. A service's refusal keeps its JSON-RPC code and data
 * beside its sentence (Git's `dubious_ownership`), for the
 * workbench to name it; the sentence alone stays what everything else reads.
 */
export type HostResult = { ok: true; value: unknown } | { ok: false; error: string; code?: number; data?: unknown };
