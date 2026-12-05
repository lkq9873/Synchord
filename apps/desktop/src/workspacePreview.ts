export type WorkspacePreviewKind = "image" | "document" | "json" | "markdown" | "csv" | "mermaid" | "text";

const imageExtensions = new Set(["bmp", "gif", "ico", "jpeg", "jpg", "png", "webp"]);
/** Read by agentd's `workspace.previewFile`: a PDF whole, Office Open XML for its text. */
const documentExtensions = new Set(["pdf", "docx", "docm", "xlsx", "xlsm", "pptx", "pptm"]);
const MAX_JSON_NODES = 500;
const MAX_TABLE_ROWS = 200;
const MAX_TABLE_COLUMNS = 32;

export function workspacePreviewKind(path: string): WorkspacePreviewKind {
  const extension = path.split("/").at(-1)?.split(".").at(-1)?.toLowerCase();
  if (extension && imageExtensions.has(extension)) return "image";
  if (extension && documentExtensions.has(extension)) return "document";
  if (extension === "md" || extension === "markdown") return "markdown";
  if (extension === "json") return "json";
  if (extension === "csv" || extension === "tsv") return "csv";
  if (extension === "mmd" || extension === "mermaid") return "mermaid";
  return "text";
}

export function parseJsonValue(content: string): { value: unknown; valid: boolean } {
  try {
    return { value: JSON.parse(content), valid: true };
  } catch {
    return { value: content, valid: false };
  }
}

export function jsonNodeCount(value: unknown, budget = MAX_JSON_NODES): number {
  if (budget <= 0) return 0;
  if (value === null || typeof value !== "object") return 1;
  if (Array.isArray(value)) {
    let count = 1;
    for (const entry of value) {
      if (count >= budget) return budget;
      count += jsonNodeCount(entry, budget - count);
    }
    return count;
  }
  let count = 1;
  for (const entry of Object.values(value as Record<string, unknown>)) {
    if (count >= budget) return budget;
    count += jsonNodeCount(entry, budget - count);
  }
  return count;
}

export function jsonPreviewTruncated(value: unknown): boolean {
  return jsonNodeCount(value) >= MAX_JSON_NODES;
}

export interface DelimitedTable {
  delimiter: "," | "\t";
  headers: string[];
  rows: string[][];
  truncated: boolean;
}

export function parseDelimitedTable(content: string, path: string): DelimitedTable {
  const delimiter: "," | "\t" = path.toLowerCase().endsWith(".tsv") || content.includes("\t") ? "\t" : ",";
  const lines = content.replace(/^\uFEFF/, "").split(/\r?\n/);
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  const truncated = lines.length > MAX_TABLE_ROWS + 1;
  const selected = lines.slice(0, MAX_TABLE_ROWS + 1);
  const parsed = selected.map((line) => parseDelimitedLine(line, delimiter).slice(0, MAX_TABLE_COLUMNS));
  const headers = parsed[0] ?? [];
  const rows = parsed.slice(1);
  return { delimiter, headers, rows, truncated };
}

function parseDelimitedLine(line: string, delimiter: "," | "\t"): string[] {
  const values: string[] = [];
  let current = "";
  let quoted = false;
  for (let index = 0; index < line.length; index += 1) {
    const character = line[index];
    if (quoted) {
      if (character === "\"" && line[index + 1] === "\"") {
        current += "\"";
        index += 1;
      } else if (character === "\"") quoted = false;
      else current += character;
      continue;
    }
    if (character === "\"") quoted = true;
    else if (character === delimiter) {
      values.push(current);
      current = "";
    } else current += character;
  }
  values.push(current);
  return values;
}

export function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export const maxJsonPreviewNodes = MAX_JSON_NODES;
