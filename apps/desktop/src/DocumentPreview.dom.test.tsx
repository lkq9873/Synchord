// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { columnName, DocumentPreview } from "./DocumentPreview";
import type { PreviewWorkspaceFileResponse } from "./generated/PreviewWorkspaceFileResponse";

afterEach(cleanup);

const answer = (preview: PreviewWorkspaceFileResponse["preview"], truncated = false): PreviewWorkspaceFileResponse => ({ path: "f", byteLen: 1, revision: "1:1:1", preview, truncated });

it("frames a PDF from its bytes and lets the blob go when it closes", () => {
  // jsdom makes no object URLs; the browser's two are stood in for here.
  const created: Blob[] = [];
  const revoke = vi.fn();
  const urls = URL as unknown as { createObjectURL?: (blob: Blob) => string; revokeObjectURL?: (url: string) => void };
  urls.createObjectURL = (blob) => { created.push(blob); return "blob:synchord://workbench/1"; };
  urls.revokeObjectURL = revoke;
  try {
    const { unmount } = render(<DocumentPreview document={answer({ kind: "pdf", data_base64: btoa("%PDF-1.4") })} name="paper.pdf" />);
    const frame = screen.getByTitle("paper.pdf");
    expect(frame.getAttribute("src")).toBe("blob:synchord://workbench/1");
    expect(created[0]?.type).toBe("application/pdf");
    expect(created[0]?.size).toBe(8);
    unmount();
    expect(revoke).toHaveBeenCalledWith("blob:synchord://workbench/1");
  } finally {
    delete urls.createObjectURL;
    delete urls.revokeObjectURL;
  }
});

it("reads a document's headings, lists and tables, and says when it is cut short", () => {
  render(<DocumentPreview document={answer({ kind: "document", blocks: [
    { type: "paragraph", text: "Plan", heading: 1 },
    { type: "paragraph", text: "an item", list_item: true },
    { type: "table", rows: [["a", "b"]] },
  ] }, true)} name="plan.docx" />);
  expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Plan");
  expect(screen.getByText("an item").className).toBe("document-list-item");
  expect(screen.getByRole("table").textContent).toBe("ab");
  expect(screen.getByRole("status").textContent).toBe("This preview shows only part of the file.");
});

it("draws a worksheet with its column letters and row numbers, and switches sheets", () => {
  const onSelectSheet = vi.fn();
  render(<DocumentPreview document={answer({ kind: "workbook", sheets: ["Data", "Notes"], sheet: { name: "Data", rows: [["Name", "12.5"], ["", "50%"]], rowCount: 2000, columnCount: 40 } })} name="book.xlsx" onSelectSheet={onSelectSheet} />);
  const table = screen.getByRole("table");
  expect(within(table).getAllByRole("columnheader").map((cell) => cell.textContent)).toEqual(["A", "B"]);
  expect(within(table).getAllByRole("rowheader").map((cell) => cell.textContent)).toEqual(["1", "2"]);
  expect(screen.getByText("12.5").className).toBe("numeric");
  expect(screen.getByText("Name").className).toBe("");
  expect(screen.getByText("First 2 of 2,000 rows · 2 of 40 columns")).toBeTruthy();
  expect(screen.getByRole("tab", { name: "Data" }).getAttribute("aria-selected")).toBe("true");
  fireEvent.click(screen.getByRole("tab", { name: "Data" }));
  expect(onSelectSheet).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("tab", { name: "Notes" }));
  expect(onSelectSheet).toHaveBeenCalledWith("Notes");
  expect(columnName(25)).toBe("Z");
  expect(columnName(26)).toBe("AA");
  expect(columnName(701)).toBe("ZZ");
});

it("lists slides with their titles, and says when one has no text", () => {
  render(<DocumentPreview document={answer({ kind: "slides", slides: [
    { number: 1, title: "Quarterly review", paragraphs: ["First point"] },
    { number: 2, paragraphs: [] },
  ] })} name="deck.pptx" />);
  expect(within(screen.getByRole("listitem", { name: "Slide 1" })).getByText("Quarterly review").tagName).toBe("STRONG");
  expect(within(screen.getByRole("listitem", { name: "Slide 2" })).getByText("No text on this slide.")).toBeTruthy();
});
