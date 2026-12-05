import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { StateMark, type MarkState } from "./stateMarks";
import { ToolImages } from "./ToolImages";
import type { ToolCallStatus } from "./generated/ToolCallStatus";
import type { ToolDetail } from "./generated/ToolDetail";
import type { ToolActivity } from "./sessionHydration";

type GeneratedMedia = Extract<ToolDetail, { type: "generated_media" }>;

const MARK: Record<ToolCallStatus, MarkState> = {
  pending: "waiting",
  in_progress: "running",
  completed: "completed",
  cancelled: "cancelled",
  failed: "failed",
};

/**
 * What the Agent generated -- Grok Build's Imagine tools, Codex's image
 * generation -- shown as the picture itself, as their own apps show it: what
 * was asked for, the image once made, and where the Agent saved it. A video
 * is named by where it was saved.
 */
export function GeneratedMediaRow({ tool, detail, sessionId }: { tool: ToolActivity; detail: GeneratedMedia; sessionId?: string }) {
  const text = useUiText().timeline;
  const running = tool.status === "in_progress" || tool.status === "pending";
  const failed = tool.status === "failed" || tool.status === "cancelled";
  const label = failed ? text.generationFailed
    : detail.media === "video" ? (running ? text.generatingVideo : text.generatedVideo)
      : running ? text.generatingImage : text.generatedImage;
  return (
    <div className="tool-activity generated-media" data-media={detail.media} data-status={tool.status}>
      <div className="tool-activity-row">
        <span className="tool-activity-icon" aria-hidden="true"><Icon name="image" size={13} /></span>
        <span className="tool-activity-verb">{label}</span>
        <span className="tool-activity-status" title={text.toolStatus[tool.status]}><StateMark state={MARK[tool.status]} /><span className="visually-hidden">{text.toolStatus[tool.status]}</span></span>
      </div>
      {detail.prompt && <p className="generated-media-prompt" title={detail.prompt}>{detail.prompt}</p>}
      {detail.images?.length ? <ToolImages images={detail.images} sessionId={sessionId} /> : null}
      {detail.path && <small className="tool-activity-note generated-media-path" title={detail.path}>{text.savedTo(detail.path)}</small>}
    </div>
  );
}
