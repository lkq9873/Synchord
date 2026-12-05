import { COMPANION_DROP_LIMITS, COMPANION_REPLY_LIMIT, type CompanionDroppedFile } from "../../src/desktopHostContract";
import type { MachineStatus } from "../../src/machineStatus";

/**
 * What the companion may ask of the workbench: words
 * for a conversation, an answer to an approval, files for a composer. The
 * companion window owns no conversation, so each request is held to what it
 * was shown -- the status the workbench last published -- before the
 * workbench, which decides, hears of it.
 */

function text(value: unknown, most: number): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= most && !value.includes("\0");
}

function shown(status: MachineStatus, sessionId: unknown): sessionId is string {
  return typeof sessionId === "string" && status.sessions.some((session) => session.sessionId === sessionId);
}

export function companionReply(payload: unknown, status: MachineStatus): { sessionId: string; text: string } {
  const { sessionId, text: words } = (payload ?? {}) as { sessionId?: unknown; text?: unknown };
  if (!shown(status, sessionId)) throw new Error("The companion can only reply in a conversation it shows.");
  const trimmed = typeof words === "string" ? words.trim() : "";
  if (!text(trimmed, COMPANION_REPLY_LIMIT)) throw new Error(`A reply from the companion is 1 to ${COMPANION_REPLY_LIMIT} characters.`);
  return { sessionId, text: trimmed };
}

export function companionAnswer(payload: unknown, status: MachineStatus): { sessionId: string; approvalId: string; optionId: string } {
  const { sessionId, approvalId, optionId } = (payload ?? {}) as { sessionId?: unknown; approvalId?: unknown; optionId?: unknown };
  const approval = status.approvals?.find((item) => item.sessionId === sessionId && item.approvalId === approvalId);
  // One that asks for more than its call is answered where all of it is shown.
  if (!approval?.simple || !approval.options.some((option) => option.optionId === optionId)) {
    throw new Error("The companion can only answer an approval it shows, with one of its options.");
  }
  return { sessionId: approval.sessionId, approvalId: approval.approvalId, optionId: optionId as string };
}

export function companionDrop(payload: unknown, status: MachineStatus): { sessionId?: string; files: CompanionDroppedFile[] } {
  const { sessionId, files } = (payload ?? {}) as { sessionId?: unknown; files?: unknown };
  if (sessionId !== undefined && !shown(status, sessionId)) throw new Error("The companion can only name a conversation it shows.");
  if (!Array.isArray(files) || files.length === 0 || files.length > COMPANION_DROP_LIMITS.files) {
    throw new Error(`The companion hands over 1 to ${COMPANION_DROP_LIMITS.files} files at once.`);
  }
  const checked = files.map((file): CompanionDroppedFile => {
    const { name, type, lastModified, bytes } = (file ?? {}) as Partial<Record<keyof CompanionDroppedFile, unknown>>;
    // IPC hands a typed array over as one; a plain ArrayBuffer is taken too.
    const data = bytes instanceof Uint8Array ? bytes : bytes instanceof ArrayBuffer ? new Uint8Array(bytes) : undefined;
    if (!text(name, 255) || /[\\/]/.test(name) || typeof type !== "string" || type.length > 127
      || typeof lastModified !== "number" || !Number.isFinite(lastModified) || !data || data.byteLength > COMPANION_DROP_LIMITS.bytes) {
      throw new Error(`A file from the companion is a named file of at most ${COMPANION_DROP_LIMITS.bytes / 1024 / 1024} MiB.`);
    }
    return { name, type, lastModified, bytes: data };
  });
  return { ...(sessionId !== undefined ? { sessionId } : {}), files: checked };
}
