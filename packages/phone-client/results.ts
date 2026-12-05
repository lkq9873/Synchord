import type { ReadToolImageResponse } from "../../apps/desktop/src/generated/ReadToolImageResponse";
import type { ToolOutputPage } from "../../apps/desktop/src/generated/ToolOutputPage";
import type { SessionTaskOutput } from "../../apps/desktop/src/generated/SessionTaskOutput";
import type { ListSubagentsResponse } from "../../apps/desktop/src/generated/ListSubagentsResponse";
import type { ReadSubagentResponse } from "../../apps/desktop/src/generated/ReadSubagentResponse";
import type { SessionLaunchOptions } from "../../apps/desktop/src/generated/SessionLaunchOptions";

type ReadMethod = "session.readToolImage" | "session.readToolOutput" | "task.read" | "session.subagents.list" | "session.subagents.read" | "session.launchOptions";
type Reader = <T>(method: ReadMethod, params: Record<string, unknown>) => Promise<T>;

export class PhoneResultError extends Error {
  constructor(message: string) { super(message); this.name = "PhoneResultError"; }
}

function invalid(message: string): never { throw new PhoneResultError(message); }
const integer = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) invalid("The desktop returned an invalid recorded result.");
  return value as Record<string, unknown>;
}
function identifier(value: string, maxBytes = 128): void {
  if (typeof value !== "string" || !value || /[\p{Cc}\p{Cs}]/u.test(value)) invalid("A recorded result needs a valid id.");
  // No Buffer/TextEncoder dependency in the native runtime. Match the gateway's
  // UTF-8 limits, including non-ASCII task ids. No path parameter is exposed.
  let bytes = 0;
  for (const character of value) {
    const code = character.codePointAt(0)!;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    if (bytes > maxBytes) invalid("The recorded result id is too long.");
  }
}

/** One recorded conversation and one verified connection generation. */
export class PhoneSessionResults {
  constructor(readonly sessionId: string, private readonly read: Reader) { identifier(sessionId); }

  async toolImage(imageId: string): Promise<ReadToolImageResponse> {
    identifier(imageId);
    const value = object(await this.read<unknown>("session.readToolImage", { sessionId: this.sessionId, imageId }));
    const { mimeType, dataBase64, byteLen } = value;
    if (value.imageId !== imageId || typeof mimeType !== "string" || !["image/png", "image/jpeg", "image/gif", "image/webp"].includes(mimeType)
      || typeof dataBase64 !== "string" || !dataBase64 || !integer(byteLen) || byteLen === 0
      || dataBase64.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/.test(dataBase64)) {
      invalid("The desktop returned an invalid recorded image.");
    }
    const padding = dataBase64.endsWith("==") ? 2 : dataBase64.endsWith("=") ? 1 : 0;
    if (dataBase64.length / 4 * 3 - padding !== byteLen) invalid("The recorded image's byte count does not match its data.");
    return { imageId, mimeType, dataBase64, byteLen };
  }

  /** Offset is a byte cursor supplied by the preceding page, not text.length. */
  async toolOutput(toolCallId: string, offset = 0): Promise<ToolOutputPage> {
    identifier(toolCallId);
    if (!integer(offset)) invalid("The recorded output offset must be a nonnegative safe integer.");
    const value = object(await this.read<unknown>("session.readToolOutput", { sessionId: this.sessionId, toolCallId, offset }));
    const { text, nextOffset, end } = value;
    if (typeof text !== "string" || !integer(nextOffset) || typeof end !== "boolean" || nextOffset < offset || (!end && nextOffset === offset)) {
      invalid("The desktop returned a recorded output page without a valid next offset.");
    }
    return { text, nextOffset, end };
  }

  /** Absent output stays absent; retained tasks need no live Agent observation. */
  async task(taskId: string): Promise<SessionTaskOutput> {
    identifier(taskId, 1024);
    const value = object(await this.read<unknown>("task.read", { sessionId: this.sessionId, taskId }));
    if (value.output === undefined) return {};
    const output = object(value.output);
    if (typeof output.text !== "string" || (output.omittedBytes !== undefined && !integer(output.omittedBytes))) {
      invalid("The desktop returned an invalid recorded task output.");
    }
    return { output: { text: output.text, ...(output.omittedBytes !== undefined ? { omittedBytes: output.omittedBytes } : {}) } };
  }

  /** The conversation's subagents as the Agent reports them now (the desktop's Subagents tab). */
  async subagents(): Promise<ListSubagentsResponse> {
    const value = object(await this.read<unknown>("session.subagents.list", { sessionId: this.sessionId }));
    if (!Array.isArray(value.subagents) || typeof value.subagentsOmitted !== "boolean" || !value.subagents.every(summary)) {
      invalid("The desktop returned an invalid subagent list.");
    }
    return value as ListSubagentsResponse;
  }

  /**
   * What the conversation was started with and keeps (`session.launchOptions`):
   * its appended system prompt and its tool limits. A desktop too old to
   * say rejects the method; the caller then says nothing.
   */
  async launchOptions(): Promise<SessionLaunchOptions> {
    const value = object(await this.read<unknown>("session.launchOptions", { sessionId: this.sessionId }));
    const limits = object(value.toolRestrictions);
    const strings = (list: unknown) => list === undefined || (Array.isArray(list) && list.every((entry) => typeof entry === "string"));
    const flags = ["disableWebTools", "disableSubagents", "disableWrite", "disableShell", "disableRequestUserInput"] as const;
    if ((value.appendSystemPrompt !== undefined && typeof value.appendSystemPrompt !== "string") || !strings(limits.allowTools) || !strings(limits.disallowTools)
      || flags.some((key) => limits[key] !== undefined && typeof limits[key] !== "boolean")
      || (limits.webSearchMode !== undefined && !["disabled", "cached", "live"].includes(limits.webSearchMode as string))
      || (limits.sandboxNetwork !== undefined && typeof limits.sandboxNetwork !== "string")) {
      invalid("The desktop returned invalid start choices.");
    }
    return { toolRestrictions: limits as SessionLaunchOptions["toolRestrictions"], ...(value.appendSystemPrompt !== undefined ? { appendSystemPrompt: value.appendSystemPrompt as string } : {}) };
  }

  /** One subagent's own conversation, its retained tail, oldest first; read-only. */
  async subagent(subagentId: string): Promise<ReadSubagentResponse> {
    identifier(subagentId, 256);
    const value = object(await this.read<unknown>("session.subagents.read", { sessionId: this.sessionId, subagentId }));
    if (!summary(value.subagent) || (value.subagent as { id: unknown }).id !== subagentId || !Array.isArray(value.items)
      || typeof value.itemsOmitted !== "boolean" || !value.items.every(item)) {
      invalid("The desktop returned an invalid subagent conversation.");
    }
    return value as ReadSubagentResponse;
  }
}

const SUBAGENT_STATUS = new Set(["idle", "running", "waiting_for_approval", "waiting_for_input", "not_loaded", "error", "unknown"]);
const ITEM_KINDS = new Set(["user_message", "assistant_message", "reasoning_summary", "tool", "notice"]);
function item(value: unknown): boolean {
  const entry = value as Record<string, unknown> | null;
  return !!entry && typeof entry === "object" && typeof entry.id === "string" && typeof entry.text === "string"
    && typeof entry.kind === "string" && ITEM_KINDS.has(entry.kind) && typeof entry.contentOmitted === "boolean";
}
function summary(value: unknown): boolean {
  const entry = value as Record<string, unknown> | null;
  return !!entry && typeof entry === "object" && typeof entry.id === "string" && !!entry.id && typeof entry.status === "string"
    && SUBAGENT_STATUS.has(entry.status) && (entry.lastMessage === undefined || item(entry.lastMessage));
}
