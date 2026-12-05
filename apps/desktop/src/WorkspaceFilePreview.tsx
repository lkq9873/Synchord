import type { ReadWorkspaceFileResponse } from "./generated/ReadWorkspaceFileResponse";
import type { ReadWorkspaceImageResponse } from "./generated/ReadWorkspaceImageResponse";
import type { RelPath } from "./generated/RelPath";
import { CsvTable } from "./CsvTable";
import { DocumentPreview } from "./DocumentPreview";
import type { PreviewWorkspaceFileResponse } from "./generated/PreviewWorkspaceFileResponse";
import { FileContent } from "./FileContent";
import { JsonTree } from "./JsonTree";
import { MermaidDiagram } from "./MermaidDiagram";
import { RichMessage } from "./RichMessage";
import { formatByteSize, parseJsonValue, workspacePreviewKind } from "./workspacePreview";
import type { WorkspaceReference } from "./workspaceReferences";
import { useUiText } from "./locale";

export function WorkspaceFilePreview({
  document,
  file,
  image,
  line,
  onLoadWindow,
  onOpenReference,
  onSelectSheet,
  path,
  workspacePath,
}: {
  document?: PreviewWorkspaceFileResponse;
  file?: ReadWorkspaceFileResponse;
  image?: ReadWorkspaceImageResponse;
  line?: number;
  onLoadWindow?: (offsetBytes: number) => void;
  onOpenReference: (reference: WorkspaceReference) => void;
  onSelectSheet?: (sheet: string) => void;
  path: RelPath;
  workspacePath: string;
}) {
  const text = useUiText().workspaceBrowser;
  if (document) return <DocumentPreview document={document} name={path.split("/").at(-1) ?? path} onSelectSheet={onSelectSheet} />;
  if (image) {
    return (
      <div className="image-preview">
        <img alt={path.split("/").at(-1) ?? path} src={`data:${image.mimeType};base64,${image.dataBase64}`} />
      </div>
    );
  }
  if (!file) return <div className="file-state">{text.previewUnavailable}</div>;

  const windowBanner = (file.truncated || file.offsetBytes > 0) && (
    <div className="file-window-banner" role="status">
      <span>
        {text.windowShowing(formatByteSize(file.offsetBytes), formatByteSize(Math.min(file.byteLen, file.nextOffsetBytes ?? file.byteLen)), formatByteSize(file.byteLen))}
      </span>
      {onLoadWindow && (
        <span className="file-window-actions">
          <button disabled={file.offsetBytes === 0} onClick={() => onLoadWindow(Math.max(0, file.offsetBytes - 1_048_576))} type="button">{text.previousWindow}</button>
          <button disabled={!file.nextOffsetBytes} onClick={() => file.nextOffsetBytes !== undefined && onLoadWindow(file.nextOffsetBytes)} type="button">{text.nextWindow}</button>
        </span>
      )}
    </div>
  );

  if (line !== undefined) {
    return (
      <>
        {windowBanner}
        <FileContent content={file.content} line={line} path={file.path} startLine={file.startLine} />
      </>
    );
  }

  const kind = workspacePreviewKind(path);
  if (kind === "markdown") {
    return (
      <>
        {windowBanner}
        <div className="markdown-file-preview"><RichMessage onOpenReference={onOpenReference} workspacePath={workspacePath}>{file.content}</RichMessage></div>
      </>
    );
  }
  if (kind === "json") {
    const parsed = parseJsonValue(file.content);
    return (
      <>
        {windowBanner}
        {!parsed.valid && <div className="file-warning">{text.jsonInvalid}</div>}
        {parsed.valid ? <JsonTree value={parsed.value} /> : <FileContent content={file.content} path={file.path} startLine={file.startLine} />}
      </>
    );
  }
  if (kind === "csv") {
    return (
      <>
        {windowBanner}
        <CsvTable content={file.content} path={path} />
      </>
    );
  }
  if (kind === "mermaid") {
    return (
      <>
        {windowBanner}
        <MermaidDiagram source={file.content} />
      </>
    );
  }
  return (
    <>
      {windowBanner}
      <FileContent content={file.content} path={file.path} startLine={file.startLine} />
    </>
  );
}
