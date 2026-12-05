import { useMemo, useState } from "react";

import { DiffContent } from "./DiffContent";
import { languageForPath } from "./highlight";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import type { ToolText } from "./generated/ToolText";
import { turnFileReference, turnFiles, type TurnDiffFile } from "./turnDiff";
import type { WorkspaceReference } from "./workspaceReferences";

export function TurnChanges({ diff, workspacePath, onOpenReference }: {
  diff: ToolText;
  workspacePath: string;
  onOpenReference: (reference: WorkspaceReference) => void;
}) {
  const text = useUiText().timeline;
  const files = useMemo(() => turnFiles(diff.text), [diff.text]);
  // One line until asked: a turn that touched many files was a long read
  // before the next message.
  const [expanded, setExpanded] = useState(false);
  const complete = !diff.omittedBytes && files.every((file) => file.path);
  const stat = complete && files.every((file) => !file.binary) && files.some((file) => file.hasHunks)
    ? files.reduce((sum, file) => ({ added: sum.added + file.added, removed: sum.removed + file.removed }), { added: 0, removed: 0 }) : undefined;
  return <section className="turn-changes" aria-label={text.turnChanges}>
    <button className="turn-changes-header" type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
      <Icon name="diff" size={15} /><strong>{text.turnChanges}</strong>
      {files.length > 0 && complete && <span>{text.files(files.length)}</span>}
      {stat && <DiffStat {...stat} />}
      <span className={`turn-changes-chevron ${expanded ? "expanded" : ""}`}><Icon name="chevron" size={13} /></span>
    </button>
    {expanded && <>
      {files.length > 0 ? <ul className="turn-changes-files">{files.map((file, index) => <ChangedFile key={`${file.path ?? "raw"}:${index}`} file={file} partial={Boolean(diff.omittedBytes)} workspacePath={workspacePath} onOpenReference={onOpenReference} />)}</ul>
        : <p className="turn-changes-note">{diff.omittedBytes ? text.partialDiff : text.noRemainingChanges}</p>}
      {files.length > 0 && <p className="turn-changes-note">{diff.omittedBytes ? text.partialDiff : text.recordedDiff}</p>}
    </>}
  </section>;
}

function ChangedFile({ file, partial, workspacePath, onOpenReference }: {
  file: TurnDiffFile;
  partial: boolean;
  workspacePath: string;
  onOpenReference: (reference: WorkspaceReference) => void;
}) {
  const text = useUiText().timeline;
  const [expanded, setExpanded] = useState(false);
  const relative = turnFileReference(file.path, workspacePath);
  const path = relative ?? file.path ?? text.rawDiff;
  const slash = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const previous = file.change === "moved" ? turnFileReference(file.previousPath, workspacePath) ?? file.previousPath : undefined;
  return <li className="turn-changed-file">
    <button className="turn-changed-file-row" type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)} title={previous ? `${previous} → ${path}` : path}>
      <span className={`turn-changes-chevron ${expanded ? "expanded" : ""}`}><Icon name="chevron" size={12} /></span>
      <span className="turn-changed-file-name"><strong>{path.slice(slash + 1)}</strong>{slash >= 0 && <small>{path.slice(0, slash)}</small>}{previous && <small>← {previous}</small>}</span>
      {file.hasHunks && !partial && !file.binary && <DiffStat added={file.added} removed={file.removed} />}
      <span className={`turn-change-kind ${file.change}`} title={text.change[file.change]} aria-label={text.change[file.change]}>{({ added: "+", deleted: "−", modified: "M", moved: "→" })[file.change]}</span>
    </button>
    {expanded && <div className="turn-changed-file-body">
      {relative && file.change !== "deleted" && <button className="text-button turn-change-open" type="button" onClick={() => onOpenReference({ path: relative })}>{text.openCurrentFile}<Icon name="chevron" size={12} /></button>}
      {file.binary && <p className="turn-changes-note">{text.binaryDiff}</p>}
      <div className="turn-recorded-diff"><DiffContent compact language={file.path ? languageForPath(file.path) : undefined} patch={file.patch} /></div>
    </div>}
  </li>;
}

function DiffStat({ added, removed }: { added: number; removed: number }) {
  return <span className="tool-diff-stat"><span className="added">+{added}</span><span className="removed">−{removed}</span></span>;
}
