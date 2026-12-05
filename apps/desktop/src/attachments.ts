import type { AttachmentSummary } from "./generated/AttachmentSummary";
import type { TurnAttachment } from "./generated/TurnAttachment";

export interface PendingAttachment {
  id: string;
  summary: AttachmentSummary;
  wire: TurnAttachment;
}

const MAX_ATTACHMENTS = 8;
const MAX_TEXT_BYTES = 512 * 1024;
const MAX_IMAGE_BYTES = 4 * 1024 * 1024;
const MAX_FILE_BYTES = 8 * 1024 * 1024;
/** PDF and Office Open XML files, by extension: Windows often gives them no type. */
const DOCUMENT_TYPES: Readonly<Record<string, string>> = {
  pdf: "application/pdf",
  docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  pptx: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
};

/**
 * What a conversation's Agent does with a PDF or Office file: the
 * types it reads as the file (`SessionSnapshot.fileInputMediaTypes`); an
 * Office file it does not read goes as the text Synchord reads from it, a
 * PDF it does not read is not attached.
 */
export interface DocumentReader {
  agentName: string;
  native: readonly string[];
}
const MAX_TOTAL_BYTES = 8 * 1024 * 1024;
const IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);
const TEXT_EXTENSIONS = new Set([
  "txt", "md", "mdx", "json", "jsonl", "yaml", "yml", "toml", "xml", "csv", "tsv",
  "js", "jsx", "ts", "tsx", "css", "scss", "html", "rs", "py", "go", "java", "kt",
  "c", "h", "cc", "cpp", "hpp", "cs", "rb", "php", "sh", "bash", "zsh", "fish", "sql",
  "graphql", "gql", "proto", "log", "diff", "patch",
]);

export function formatAttachmentSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.ceil(bytes / 1024)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function workspaceReferenceAttachment(
  path: string,
  mediaType: string,
  sizeBytes: number,
): PendingAttachment {
  const name = path.split("/").at(-1) ?? path;
  validateName(name);
  return {
    id: `workspace:${path}`,
    summary: { name: path, mediaType, sizeBytes },
    wire: { type: "workspace_file", path, media_type: mediaType, size_bytes: sizeBytes },
  };
}

export function appendWorkspaceReference(
  existing: PendingAttachment[],
  path: string,
  mediaType: string,
  sizeBytes: number,
): PendingAttachment[] {
  const attachment = workspaceReferenceAttachment(path, mediaType, sizeBytes);
  if (existing.some((item) => item.id === attachment.id)) return existing;
  if (existing.length >= MAX_ATTACHMENTS) throw new Error(`A turn supports at most ${MAX_ATTACHMENTS} attachments.`);
  if (existing.reduce((total, item) => total + item.summary.sizeBytes, 0) + sizeBytes > MAX_TOTAL_BYTES) {
    throw new Error("Attachments exceed the 8 MiB total limit.");
  }
  return [...existing, attachment];
}

export async function attachmentsFromFiles(
  files: Iterable<File>,
  existing: PendingAttachment[],
  allowImages: boolean,
  documents: DocumentReader = { agentName: "This Agent", native: [] },
): Promise<PendingAttachment[]> {
  const additions: PendingAttachment[] = [];
  for (const file of files) {
    if (existing.length + additions.length >= MAX_ATTACHMENTS) {
      throw new Error(`A turn supports at most ${MAX_ATTACHMENTS} attachments.`);
    }
    validateName(file.name);
    const id = `${file.name}:${file.size}:${file.lastModified}`;
    if ([...existing, ...additions].some((item) => item.id === id)) continue;
    if (IMAGE_TYPES.has(file.type)) {
      if (!allowImages) throw new Error("This conversation's Agent does not take images here. Attach text or code files, or reference an image in the workspace.");
      if (file.size > MAX_IMAGE_BYTES) throw new Error(`${file.name} exceeds the 4 MiB image limit.`);
      const dataBase64 = await readBase64(file);
      additions.push({
        id,
        summary: { name: file.name, mediaType: file.type, sizeBytes: file.size },
        wire: { type: "image", name: file.name, media_type: file.type, data_base64: dataBase64 },
      });
    } else if (documentType(file)) {
      const mediaType = documentType(file)!;
      const native = documents.native.includes(mediaType);
      if (mediaType === DOCUMENT_TYPES.pdf && !native) {
        throw new Error(`${file.name} was not attached: ${documents.agentName} cannot read a PDF. Claude Code and Antigravity can.`);
      }
      if (file.size > MAX_FILE_BYTES) throw new Error(`${file.name} exceeds the 8 MiB file limit.`);
      const dataBase64 = await readBase64(file);
      additions.push({
        id,
        summary: { name: file.name, mediaType, sizeBytes: file.size, ...(native ? {} : { readAsText: true }) },
        wire: { type: "file", name: file.name, media_type: mediaType, data_base64: dataBase64 },
      });
    } else if (isTextFile(file)) {
      if (file.size > MAX_TEXT_BYTES) throw new Error(`${file.name} exceeds the 512 KiB text limit.`);
      const text = await file.text();
      additions.push({
        id,
        summary: { name: file.name, mediaType: file.type || "text/plain", sizeBytes: file.size },
        wire: { type: "text", name: file.name, media_type: file.type || "text/plain", text },
      });
    } else {
      throw new Error(`${file.name} is not a supported image, PDF, Office or text/code file.`);
    }
  }
  const combined = [...existing, ...additions];
  if (combined.reduce((total, item) => total + item.summary.sizeBytes, 0) > MAX_TOTAL_BYTES) {
    throw new Error("Attachments exceed the 8 MiB total limit.");
  }
  return combined;
}

/** `additions` joined to `existing`, within the same limits as when they were
 *  read: the list may have changed while they were. */
export function mergeAttachments(existing: PendingAttachment[], additions: PendingAttachment[]): PendingAttachment[] {
  const combined = [...existing, ...additions.filter((item) => !existing.some((present) => present.id === item.id))];
  if (combined.length > MAX_ATTACHMENTS) throw new Error(`A turn supports at most ${MAX_ATTACHMENTS} attachments.`);
  if (combined.reduce((total, item) => total + item.summary.sizeBytes, 0) > MAX_TOTAL_BYTES) {
    throw new Error("Attachments exceed the 8 MiB total limit.");
  }
  return combined;
}

function documentType(file: File): string | undefined {
  return DOCUMENT_TYPES[file.name.toLocaleLowerCase().split(".").at(-1) ?? ""];
}

function isTextFile(file: File): boolean {
  if (file.type.startsWith("text/")) return true;
  const extension = file.name.toLocaleLowerCase().split(".").at(-1) ?? "";
  return TEXT_EXTENSIONS.has(extension);
}

function validateName(name: string): void {
  const lower = name.trim().toLocaleLowerCase();
  const credentialShaped = lower === ".env" || lower.startsWith(".env.")
    || ["id_rsa", "id_ed25519", "credentials", "credentials.json"].includes(lower)
    || [".pem", ".key", ".p12", ".pfx"].some((suffix) => lower.endsWith(suffix));
  if (credentialShaped) throw new Error(`Synchord refuses to attach credential-shaped file ${name}.`);
}

function readBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error(`Could not read ${file.name}.`));
    reader.onload = () => {
      const result = String(reader.result ?? "");
      const separator = result.indexOf(",");
      if (separator < 0) reject(new Error(`Could not encode ${file.name}.`));
      else resolve(result.slice(separator + 1));
    };
    reader.readAsDataURL(file);
  });
}
