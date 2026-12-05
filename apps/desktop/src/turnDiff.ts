import type { FileChangeKind } from "./generated/FileChangeKind";

export interface TurnDiffFile {
  path?: string;
  previousPath?: string;
  change: FileChangeKind;
  patch: string;
  added: number;
  removed: number;
  hasHunks: boolean;
  binary: boolean;
}

/** Parse recorded unified patches, never the current working tree. Hunk
 * lengths distinguish file headers from source lines beginning ---/+++.
 * Unknown formats remain readable without inventing a file name. */
export function parseTurnDiff(patch: string): TurnDiffFile[] {
  const files: TurnDiffFile[] = [];
  let current: TurnDiffFile | undefined;
  let lines: string[] = [];
  let oldRemaining = 0;
  let newRemaining = 0;
  let sawOldHeader = false;
  const flush = () => {
    if (current) files.push({ ...current, patch: lines.join("\n") });
    lines = [];
    current = undefined;
    sawOldHeader = false;
  };
  for (const line of patch.split("\n")) {
    const inHunk = oldRemaining > 0 || newRemaining > 0;
    if (line.startsWith("diff --git ") || (!inHunk && line.startsWith("--- ") && sawOldHeader)) flush();
    if (!current) {
      current = { change: "modified", patch: "", added: 0, removed: 0, hasHunks: false, binary: false };
      oldRemaining = newRemaining = 0;
    }
    lines.push(line);
    const hunk = line.match(/^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/);
    if (hunk) {
      oldRemaining = Number(hunk[1] ?? 1);
      newRemaining = Number(hunk[2] ?? 1);
      current.hasHunks = true;
    } else if (oldRemaining > 0 || newRemaining > 0) {
      if (line.startsWith("+")) { current.added += 1; newRemaining -= 1; }
      else if (line.startsWith("-")) { current.removed += 1; oldRemaining -= 1; }
      else if (line.startsWith(" ")) { oldRemaining -= 1; newRemaining -= 1; }
    } else if (line.startsWith("diff --git ")) {
      // The ---/+++ pair takes precedence. These names also cover binary and
      // mode-only changes which have no such pair.
      const header = line.slice(11);
      const quoted = header.match(/^("(?:[^"\\]|\\.)*") ("(?:[^"\\]|\\.)*"|b\/.*)$/);
      const split = header.lastIndexOf(" b/");
      const before = quoted?.[1] ?? (split >= 0 ? header.slice(0, split) : undefined);
      const after = quoted?.[2] ?? (split >= 0 ? header.slice(split + 1) : undefined);
      current.previousPath = before ? diffPath(before, true) : undefined;
      current.path = after ? diffPath(after, true) : undefined;
    } else if (line.startsWith("--- ")) {
      sawOldHeader = true;
      const before = diffPath(line.slice(4), true);
      if (before === "/dev/null") current.change = "added";
      else { current.previousPath = before; current.path ??= before; }
    } else if (line.startsWith("+++ ")) {
      const after = diffPath(line.slice(4), true);
      if (after === "/dev/null") { current.change = "deleted"; current.path = current.previousPath; }
      else current.path = after;
    } else if (line.startsWith("new file mode ")) current.change = "added";
    else if (line.startsWith("deleted file mode ")) current.change = "deleted";
    else if (line.startsWith("rename from ")) { current.previousPath = diffPath(line.slice(12)); current.change = "moved"; }
    else if (line.startsWith("rename to ")) { current.path = diffPath(line.slice(10)); current.change = "moved"; }
    else if (line.startsWith("Binary files ") || line === "GIT binary patch") current.binary = true;
  }
  flush();
  return files.filter((file) => file.patch.trim());
}

/**
 * The files a turn changed, each once. The service puts most Agents' turns
 * together from the edits they report, so a file edited twice has two
 * patches: they are kept in turn under its one name, and its lines counted
 * are theirs together.
 */
export function turnFiles(patch: string): TurnDiffFile[] {
  const files: TurnDiffFile[] = [];
  for (const next of parseTurnDiff(patch)) {
    const at = next.path === undefined ? -1 : files.findIndex((file) => file.path === next.path);
    if (at < 0) files.push(next);
    else files[at] = joined(files[at], next);
  }
  return files;
}

/** Two changes of one file as one: made and then edited is made, edited and then deleted is deleted. */
function joined(before: TurnDiffFile, next: TurnDiffFile): TurnDiffFile {
  const change = next.change === "deleted" ? "deleted"
    : before.change === "deleted" ? "modified"
      : before.change;
  return {
    ...before, change,
    patch: `${before.patch.replace(/\n+$/, "")}\n${next.patch}`,
    added: before.added + next.added,
    removed: before.removed + next.removed,
    hasHunks: before.hasHunks || next.hasHunks,
    binary: before.binary || next.binary,
  };
}

function diffPath(value: string, prefixed = false): string | undefined {
  let path = value.split("\t", 1)[0];
  if (path.startsWith('"')) {
    if (!path.endsWith('"')) return undefined;
    const bytes: number[] = [];
    const encoder = new TextEncoder();
    const escapes: Record<string, number> = { a: 7, b: 8, t: 9, n: 10, v: 11, f: 12, r: 13, '"': 34, "\\": 92 };
    const raw = path.slice(1, -1);
    for (let index = 0; index < raw.length;) {
      if (raw[index] !== "\\") {
        const point = String.fromCodePoint(raw.codePointAt(index)!);
        bytes.push(...encoder.encode(point)); index += point.length;
      } else {
        const octal = raw.slice(index + 1).match(/^[0-7]{1,3}/)?.[0];
        if (octal) { bytes.push(parseInt(octal, 8)); index += octal.length + 1; }
        else {
          const escaped = escapes[raw[index + 1]];
          if (escaped === undefined) return undefined;
          bytes.push(escaped); index += 2;
        }
      }
    }
    try { path = new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array(bytes)); }
    catch { return undefined; }
  }
  return prefixed ? path.replace(/^[ab]\//, "") : path;
}

/** Explicit file actions accept contained Agent paths, including extensionless
 * names and spaces, without interpreting URL encoding or line suffixes. */
export function turnFileReference(path: string | undefined, workspacePath: string): string | undefined {
  if (!path || /[\0-\x1f]/.test(path)) return undefined;
  const windows = /^[a-z]:[\\/]/i.test(workspacePath) || workspacePath.startsWith("\\\\");
  const root = workspacePath.replace(/\\/g, "/").replace(/\/+$/, "");
  let candidate = windows ? path.replace(/\\/g, "/") : path;
  if (candidate.startsWith("/") || /^[a-z]:/i.test(candidate)) {
    const contained = windows ? candidate.toLowerCase().startsWith(`${root.toLowerCase()}/`) : candidate.startsWith(`${root}/`);
    if (!contained) return undefined;
    candidate = candidate.slice(root.length + 1);
  }
  candidate = candidate.replace(/^\.\//, "");
  if (!candidate || candidate.includes("\\") || candidate.includes(":") || candidate.split("/").some((part) => !part || part === ".." || part === ".")) return undefined;
  return candidate;
}
