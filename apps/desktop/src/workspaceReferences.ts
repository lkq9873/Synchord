export interface WorkspaceReference {
  path: string;
  line?: number;
  column?: number;
}

export interface WorkspaceReferenceMatch extends WorkspaceReference {
  end: number;
  start: number;
  text: string;
}

// Every quantifier is bounded to POSIX NAME_MAX. `.` is inside
// `[A-Za-z0-9_@.+-]`, so `[A-Za-z0-9_@.+-]+\.` is ambiguous and an unbounded
// `+` backtracks quadratically on any long run of path-legal characters with
// no usable dot in it -- a base64 blob, a `data:` URI, a JWT. Measured on one
// unbroken token: 3737ms at 64,000 characters unbounded against 71ms bounded,
// and the Agent chooses the text. This is the defect in a second function.
//
// The obvious alternative -- dot-separated chunks whose class excludes the dot
// -- was measured and rejected: still quadratic (3604ms), and it drops the
// leading dot from `x/.hidden.txt`.
const PATH_COMPONENT_MAX = 255;
const candidatePattern = new RegExp(
  `(?:\\.{0,2}/|/)?(?:[A-Za-z0-9_@.+-]{1,${PATH_COMPONENT_MAX}}/)*`
  + `[A-Za-z0-9_@.+-]{1,${PATH_COMPONENT_MAX}}\\.[A-Za-z0-9_+-]{1,${PATH_COMPONENT_MAX}}`
  + "(?:(?::\\d+)(?::\\d+)?|#L\\d+(?:C\\d+)?)?",
  "g",
);
const commonWebSuffixes = new Set(["ai", "app", "com", "dev", "io", "net", "org"]);
const conventionalRootFiles = new Set([
  "AGENTS.md",
  "Cargo.lock",
  "Cargo.toml",
  "LICENSE",
  "LICENSE.md",
  "README.md",
  "package-lock.json",
  "package.json",
]);

function positiveInteger(value: string | undefined): number | undefined {
  if (!value) return undefined;
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : undefined;
}

export function parseWorkspaceReference(value: string, workspacePath: string): WorkspaceReference | undefined {
  let candidate = value.trim();
  if (!candidate || /[\0\r\n\t]/.test(candidate)) return undefined;

  try {
    candidate = decodeURIComponent(candidate);
  } catch {
    return undefined;
  }
  if (/[\0\r\n\t]/.test(candidate)) return undefined;
  if (candidate.startsWith("~") || /[$%{}*?\[\]<>|&`"']/u.test(candidate)) return undefined;
  const explicitPath = candidate.startsWith("./") || candidate.startsWith("/") || candidate.includes("/");

  if (/^[A-Za-z][A-Za-z\d+.-]*:/.test(candidate) && !/:\d+(?::\d+)?$/.test(candidate)) return undefined;

  let line: number | undefined;
  let column: number | undefined;
  const hashLocation = candidate.match(/#L(\d+)(?:C(\d+))?$/i);
  const colonLocation = candidate.match(/:(\d+)(?::(\d+))?$/);
  const location = hashLocation ?? colonLocation;
  if (location) {
    line = positiveInteger(location[1]);
    column = positiveInteger(location[2]);
    if (!line) return undefined;
    candidate = candidate.slice(0, -location[0].length);
  }

  const normalizedWorkspace = workspacePath.trim().replace(/\/+$/, "");
  if (candidate.startsWith("/")) {
    if (!normalizedWorkspace || (candidate !== normalizedWorkspace && !candidate.startsWith(`${normalizedWorkspace}/`))) return undefined;
    candidate = candidate.slice(normalizedWorkspace.length).replace(/^\/+/, "");
  } else {
    candidate = candidate.replace(/^\.\//, "");
  }

  if (!candidate || candidate.endsWith("/") || candidate.includes("\\")) return undefined;
  const segments = candidate.split("/");
  if (segments.some((segment) => !segment || segment === "." || segment === "..")) return undefined;
  if (segments.slice(0, -1).some((segment) => segment.includes("."))) return undefined;

  const lastSegment = segments.at(-1) ?? "";
  const suffix = lastSegment.includes(".") ? lastSegment.split(".").at(-1)?.toLowerCase() : undefined;
  if (!line && segments.length === 1 && suffix && commonWebSuffixes.has(suffix)) return undefined;
  if (!line && segments.length === 1 && !lastSegment.includes(".")) return undefined;
  if (!line && segments.length === 1 && !explicitPath && !conventionalRootFiles.has(lastSegment)) return undefined;

  return { path: candidate, line, column };
}

export function findWorkspaceReferences(text: string, workspacePath: string): WorkspaceReferenceMatch[] {
  const matches: WorkspaceReferenceMatch[] = [];
  for (const match of text.matchAll(candidatePattern)) {
    const start = match.index;
    const value = match[0];
    if (start === undefined || text.slice(Math.max(0, start - 3), start) === "://") continue;
    const previous = text[start - 1];
    if (previous === "$" || previous === "%" || previous === "~" || (previous === "{" && text[start - 2] === "$")) continue;
    const reference = parseWorkspaceReference(value, workspacePath);
    if (!reference) continue;
    matches.push({ ...reference, start, end: start + value.length, text: value });
  }
  return matches;
}

const referenceScheme = "synchord-file:";

export function encodeWorkspaceReference(reference: WorkspaceReference): string {
  return `${referenceScheme}${encodeURIComponent(JSON.stringify(reference))}`;
}

export function decodeWorkspaceReference(value: string | undefined): WorkspaceReference | undefined {
  if (!value?.startsWith(referenceScheme)) return undefined;
  try {
    const parsed = JSON.parse(decodeURIComponent(value.slice(referenceScheme.length))) as Partial<WorkspaceReference>;
    if (typeof parsed.path !== "string" || !parsed.path) return undefined;
    if (parsed.line !== undefined && (!Number.isSafeInteger(parsed.line) || parsed.line < 1)) return undefined;
    if (parsed.column !== undefined && (!Number.isSafeInteger(parsed.column) || parsed.column < 1)) return undefined;
    return { path: parsed.path, line: parsed.line, column: parsed.column };
  } catch {
    return undefined;
  }
}
