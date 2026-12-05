import { useEffect, useState } from "react";

import type { DocumentBlock } from "./generated/DocumentBlock";
import type { PreviewSheet } from "./generated/PreviewSheet";
import type { PreviewSlide } from "./generated/PreviewSlide";
import type { PreviewWorkspaceFileResponse } from "./generated/PreviewWorkspaceFileResponse";
import { useUiText } from "./locale";

/**
 * A PDF, Word, Excel or PowerPoint file in the Files panel, read only.
 *
 * A PDF is drawn by Chromium's own viewer from the bytes agentd sent: the
 * workbench window has `plugins` on and its policy frames `blob:` for this
 * alone (measured on Electron 44.4.1: without plugins the viewer frame loads
 * and stays blank). The Office files show what agentd read of them.
 */
export function DocumentPreview({ document, name, onSelectSheet }: {
  document: PreviewWorkspaceFileResponse;
  name: string;
  onSelectSheet?: (sheet: string) => void;
}) {
  const text = useUiText().workspaceBrowser;
  const preview = document.preview;
  return (
    <div className={`document-preview document-preview-${preview.kind}`}>
      {document.truncated && <div className="file-window-banner" role="status">{text.documentPartial}</div>}
      {preview.kind === "pdf" && <PdfFrame dataBase64={preview.data_base64} name={name} />}
      {preview.kind === "document" && <DocumentBody blocks={preview.blocks} />}
      {preview.kind === "workbook" && <Workbook onSelectSheet={onSelectSheet} sheet={preview.sheet} sheets={preview.sheets} />}
      {preview.kind === "slides" && <Slides slides={preview.slides} />}
    </div>
  );
}

function PdfFrame({ dataBase64, name }: { dataBase64: string; name: string }) {
  const text = useUiText().workspaceBrowser;
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    if (typeof URL.createObjectURL !== "function") return;
    const binary = atob(dataBase64);
    const bytes = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
    const next = URL.createObjectURL(new Blob([bytes], { type: "application/pdf" }));
    setUrl(next);
    return () => {
      URL.revokeObjectURL(next);
    };
  }, [dataBase64]);
  return url ? <iframe className="pdf-frame" src={url} title={name} /> : <div className="file-state">{text.openingPdf}</div>;
}

function DocumentBody({ blocks }: { blocks: DocumentBlock[] }) {
  const text = useUiText().workspaceBrowser;
  if (blocks.length === 0) return <div className="file-state">{text.documentEmpty}</div>;
  return (
    <article className="document-body">
      {blocks.map((block, index) => {
        if (block.type === "table") {
          return (
            <table className="document-table" key={index}>
              <tbody>
                {block.rows.map((row, rowIndex) => (
                  <tr key={rowIndex}>{row.map((cell, cellIndex) => <td key={cellIndex}>{cell}</td>)}</tr>
                ))}
              </tbody>
            </table>
          );
        }
        if (block.heading) {
          return <div aria-level={block.heading} className={`document-heading level-${block.heading}`} key={index} role="heading">{block.text}</div>;
        }
        return <p className={block.list_item ? "document-list-item" : undefined} key={index}>{block.text}</p>;
      })}
    </article>
  );
}

/** "A", "B", … "Z", "AA": a column's name as a spreadsheet writes it. */
export function columnName(index: number): string {
  let name = "";
  for (let rest = index + 1; rest > 0; rest = Math.floor((rest - 1) / 26)) {
    name = String.fromCharCode(65 + ((rest - 1) % 26)) + name;
  }
  return name;
}

const NUMBER = /^[-+]?(\d[\d,]*)?(\.\d+)?([eE][-+]?\d+)?%?$/;

function Workbook({ onSelectSheet, sheet, sheets }: { onSelectSheet?: (sheet: string) => void; sheet: PreviewSheet; sheets: string[] }) {
  const text = useUiText().workspaceBrowser;
  const width = sheet.rows[0]?.length ?? 0;
  const complete = sheet.rows.length >= sheet.rowCount && width >= sheet.columnCount;
  return (
    <div className="workbook-preview">
      <div className="workbook-grid">
        {sheet.rows.length === 0 ? <div className="file-state">{text.sheetEmpty}</div> : (
          <table className="sheet-table">
            <thead>
              <tr>
                <th aria-hidden="true" />
                {Array.from({ length: width }, (_, index) => <th key={index} scope="col">{columnName(index)}</th>)}
              </tr>
            </thead>
            <tbody>
              {sheet.rows.map((row, rowIndex) => (
                <tr key={rowIndex}>
                  <th scope="row">{rowIndex + 1}</th>
                  {row.map((cell, cellIndex) => <td className={cell && NUMBER.test(cell) ? "numeric" : undefined} key={cellIndex}>{cell}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      <div className="sheet-footer">
        {sheets.length > 1 && (
          <div aria-label={text.sheets} className="sheet-tabs" role="tablist">
            {sheets.map((name) => (
              <button aria-selected={name === sheet.name} className={name === sheet.name ? "active" : undefined} key={name} onClick={() => name !== sheet.name && onSelectSheet?.(name)} role="tab" type="button">{name}</button>
            ))}
          </div>
        )}
        <span className="sheet-extent">
          {complete ? text.sheetSize(sheet.rowCount, sheet.columnCount) : text.sheetShown(sheet.rows.length, sheet.rowCount, width, sheet.columnCount)}
        </span>
      </div>
    </div>
  );
}

function Slides({ slides }: { slides: PreviewSlide[] }) {
  const text = useUiText().workspaceBrowser;
  if (slides.length === 0) return <div className="file-state">{text.documentEmpty}</div>;
  return (
    <ol className="slides-preview">
      {slides.map((slide) => (
        <li aria-label={text.slide(slide.number)} className="slide-card" key={slide.number}>
          <span className="slide-number">{slide.number}</span>
          <div className="slide-text">
            {slide.title && <strong>{slide.title}</strong>}
            {slide.paragraphs.map((paragraph, index) => <p key={index}>{paragraph}</p>)}
            {!slide.title && slide.paragraphs.length === 0 && <p className="slide-empty">{text.slideEmpty}</p>}
          </div>
        </li>
      ))}
    </ol>
  );
}
