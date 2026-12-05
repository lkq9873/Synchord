// What an Agent's step says on its row, the same on the desktop and in the
// Android app: a verb for what it did and the words for what it did it to.
import { displayCommand } from "./shellDisplay";
import type { ToolActivity } from "./sessionHydration";
import type { UiText } from "./i18n";

type TimelineText = UiText["timeline"];

export function verbFor(tool: ToolActivity, text: TimelineText): string | undefined {
  const finished = tool.status === "completed" || tool.status === "failed";
  switch (tool.kind) {
    case "execute": return tool.status === "cancelled" ? tool.detail?.type === "command" && tool.detail.output ? text.stopped : text.notRun : finished ? text.ran : text.running;
    case "edit": return tool.status === "cancelled" ? text.notEdited : finished ? text.edited : text.editing;
    case "read": return tool.status === "in_progress" || tool.status === "pending" ? text.reading : text.read;
    case "search": return tool.status === "in_progress" || tool.status === "pending" ? text.searching : text.searched;
    case "fetch": return text.opened;
    case "mcp": return text.called;
    case "agent":
    case "other": return text.used;
    // A transport that reports no kind titles its tools itself.
    default: return undefined;
  }
}

/**
 * What a step says on its row and, while it runs, on its run's: the Agent's
 * own sentence about a command when it wrote one (Claude Code, Grok Build,
 * Antigravity), else the command as typed, else the file, search or name.
 * Only a command is set as code.
 */
export function stepWords(tool: ToolActivity, workspacePath?: string): { text: string; code: boolean } {
  const detail = tool.detail;
  if (detail?.type === "command" && detail.description) return { text: detail.description, code: false };
  if (detail?.type === "command" && tool.kind !== "read" && tool.kind !== "search") return { text: subjectFor(tool, workspacePath), code: true };
  return { text: subjectFor(tool, workspacePath), code: false };
}

function subjectFor(tool: ToolActivity, workspacePath?: string): string {
  const detail = tool.detail;
  if (detail?.type === "command") return tool.kind === "read" || tool.kind === "search" ? displayPath(tool.title, workspacePath) : displayCommand(detail.command).split("\n", 1)[0];
  if (detail?.type === "mcp") return `${detail.server} / ${detail.tool}`;
  if (detail?.type === "file_changes" && detail.changes.length > 0) {
    const names = detail.changes.slice(0, 3).map((change) => displayPath(change.path, workspacePath));
    return detail.changes.length > 3 ? `${names.join(", ")} +${detail.changes.length - 3}` : names.join(", ");
  }
  // Antigravity and Muse title a read or a search with its absolute path.
  if (tool.kind === "read" || tool.kind === "edit" || tool.kind === "search") return displayPath(tool.title, workspacePath);
  return tool.title;
}

export function workspaceRelative(path: string, workspacePath?: string): string | undefined {
  if (!path.startsWith("/")) return path;
  const root = workspacePath?.replace(/\/+$/, "");
  return root && path.startsWith(`${root}/`) ? path.slice(root.length + 1) : undefined;
}

/**
 * Grok Build titles a read or a listing with its own verb and the path in
 * backticks ("Read `/…/BRIEF.md`"): the path alone, the verb being the step's
 * ("已读取 Read `/…`", the UI audit of 2026-11-21).
 */
const WRAPPED_PATH = /^(?:Read|List|Search|Grep|Glob|Find|Edit|Write)\s+`([^`]+)`$/;

export function displayPath(path: string, workspacePath?: string): string {
  const bare = WRAPPED_PATH.exec(path.trim())?.[1] ?? path;
  return workspaceRelative(bare, workspacePath) ?? bare;
}
