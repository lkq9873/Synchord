import { FileChangeView, ToolTextView, displayCommand } from "./TurnTimeline";
import { Icon } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { serviceMessage } from "./serviceText";
import { RichMessage } from "./RichMessage";
import type { WorkspaceReference } from "./workspaceReferences";
import type { ApprovalDetail } from "./generated/ApprovalDetail";
import type { ApprovalEscalation } from "./generated/ApprovalEscalation";

/**
 * What the user is being asked to allow.
 *
 * The approval dialog used to show a title and two buttons. For a Codex patch
 * that title was the constant "Apply file changes", which names no file; for a
 * sandboxed command it was the command, which does not say where it runs or
 * which host it reaches. Either way the only honest way to use the dialog was
 * to deny, or to stop reading it.
 *
 * So this shows the pending call in the same components the transcript uses --
 * a command block, the file rows with their diffs -- and then, separately and
 * louder, what the decision grants beyond running that call once. Those are the
 * facts a title structurally cannot carry.
 *
 * Nothing is synthesised. An Agent that reported nothing gets `noDetail`, which
 * says so, rather than an empty card that reads as "harmless".
 */
const ignoreReference = () => undefined;

export function ApprovalDetailView({ agentName, detail, workspacePath, onOpenReference }: {
  agentName: string;
  detail?: ApprovalDetail;
  workspacePath?: string;
  /** Opens a file the plan names, as the transcript does. */
  onOpenReference?: (reference: WorkspaceReference) => void;
}) {
  const text = useUiText().approval;
  const locale = useLocale();
  // A file-change detail with no files describes nothing, so it is the absence
  // rather than an empty list under a heading.
  const tool = detail?.tool?.type === "file_changes" && detail.tool.changes.length === 0
    ? undefined
    : detail?.tool;
  const escalations = detail?.escalations ?? [];
  const omittedEscalations = detail?.omittedEscalations ?? 0;
  // Who asks, when it is not the conversation's own Agent: an Antigravity
  // subagent works in a conversation of its own and asks for itself.
  const asker = detail?.subagent ? <p className="approval-subagent">{text.subagent(detail.subagent)}</p> : null;
  if (!detail || (!tool && !detail.reason && escalations.length === 0 && omittedEscalations === 0 && detail.plan === undefined)) {
    return <>{asker}<p className="approval-detail-absent">{text.noDetail(agentName)}</p></>;
  }
  return (
    <div className="approval-detail">
      {asker}
      {/* A plan is read before it is approved, as the Agent wrote it. */}
      {detail.plan !== undefined && <section aria-label={text.plan} className="approval-plan">
        <h3>{text.plan}</h3>
        <div className="approval-plan-body"><RichMessage onOpenReference={onOpenReference ?? ignoreReference} workspacePath={workspacePath ?? ""}>{detail.plan}</RichMessage></div>
      </section>}
      {tool && <>
        <h3>{text.detailTitle}</h3>
        {tool.type === "command" && <>
          <pre className="tool-command" title={tool.command}><span aria-hidden="true">$ </span>{displayCommand(tool.command)}</pre>
          {tool.cwd && <small className="approval-detail-note">{text.inDirectory(tool.cwd)}</small>}
        </>}
        {tool.type === "file_changes" && <ul className="tool-files">
          {tool.changes.map((change) => (
            <FileChangeView change={change} key={`${change.path}:${change.movePath ?? ""}`} workspacePath={workspacePath ?? ""} />
          ))}
        </ul>}
        {tool.type === "mcp" && <>
          <p className="approval-detail-note"><code>{tool.server} / {tool.tool}</code></p>
          {tool.arguments && <ToolTextView value={tool.arguments} />}
        </>}
        {tool.type === "text" && tool.input && <ToolTextView value={tool.input} />}
      </>}
      {/* An Agent's reason keeps its words; Synchord's own (a `!` command's) is said in the reader's language. */}
      {detail.reason && <p className="approval-detail-reason"><strong>{text.reason}</strong> {serviceMessage(locale, detail.reason)}</p>}
      {(escalations.length > 0 || omittedEscalations > 0) && (
        <div className="approval-escalations">
          <h3>{text.grants}</h3>
          <ul>
            {escalations.map((escalation, index) => (
              <li key={`${escalation.type}:${index}`}>
                <span aria-hidden="true"><Icon name="warning" size={13} /></span>
                <span>{escalationText(escalation, text)}</span>
              </li>
            ))}
          </ul>
          {omittedEscalations > 0 && <p className="approval-detail-note">{text.omittedEscalations(omittedEscalations)}</p>}
        </div>
      )}
    </div>
  );
}

/** Each escalation in one sentence that names what is being handed over. */
function escalationText(
  escalation: ApprovalEscalation,
  text: ReturnType<typeof useUiText>["approval"],
): string {
  switch (escalation.type) {
    case "network":
      return escalation.host === undefined
        ? text.networkAny
        : escalation.protocol
          ? text.networkProtocol(escalation.host, escalation.protocol)
          : text.network(escalation.host);
    case "write_root":
      return text.writeRoot(escalation.path);
    case "file_system":
      return escalation.write ? text.writePath(escalation.path) : text.readPath(escalation.path);
    case "terminal_input":
      return text.terminalInput;
  }
}
