import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentHealth } from "./generated/AgentHealth";

const MAX_DIAGNOSTIC_LINES = 200;
const MAX_DIAGNOSTIC_LINE_CHARS = 4096;
const MAX_REPORT_CHARS = 256 * 1024;

function boundText(value: string, limit: number): string {
  return value.length <= limit ? value : `${value.slice(0, limit)}…[truncated]`;
}

export function redactDiagnosticLine(input: string): string {
  return boundText(input, MAX_DIAGNOSTIC_LINE_CHARS)
    .replace(/\b(authorization\s*[:=]\s*)(?:bearer\s+)?[^\s,;]+/gi, "$1[redacted]")
    .replace(/\b(api[-_]?key|access[-_]?token|refresh[-_]?token|id[-_]?token|token|cookie|secret|password)\b(\s*[:=]\s*)["']?[^\s,;"']+/gi, "$1$2[redacted]")
    // Bounded quantifiers, and they are load-bearing rather than tidy. The
    // unbounded `+` before `@` backtracks catastrophically on any long run of
    // address-legal characters with no `@` in it -- a base64 blob, a stack
    // frame, a long path -- at O(n^2): 7.2ms for one 4000-character line
    // against 0.63ms bounded, and diagnostics keep 200 of them. The limits are
    // RFC 5321's own (local-part 64, label 63) so no real address stops
    // matching.
    .replace(/(?:[a-z0-9.!#$%&'*+/=?^_`{|}~-]{1,64})@(?:[a-z0-9-]{1,63}\.){1,8}[a-z]{2,24}/gi, "[redacted-email]")
    // A Windows user folder can have spaces in its name ("C:\Users\Ada
    // Lovelace"): it runs to the next separator, not the next space, which
    // had left everything after the first word of the name in the report.
    // Windows paths are written with either slash ("C:/Users/..." in npm's
    // and Electron's own lines), and WSL's home reached from Windows is
    // "\\wsl.localhost\Ubuntu\home\name".
    .replace(/\/mnt\/([a-z])\/Users\/[^/\\\r\n"'<>|:*?]+/gi, "/mnt/$1/Users/[user]")
    .replace(/\b([a-z]):([\\/]+)Users([\\/]+)[^\\/\r\n"'<>|:*?]+/gi, "$1:$2Users$3[user]")
    .replace(/\/home\/[^/\s]+/g, "/home/[user]")
    .replace(/(\\home\\)[^\\/\s]+/gi, "$1[user]")
    .replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/gi, "[redacted-id]");
}

export function appendDiagnosticLine(lines: string[], input: string): string[] {
  return [...lines, redactDiagnosticLine(input)].slice(-MAX_DIAGNOSTIC_LINES);
}

export interface DiagnosticReportInput {
  generatedAt: string;
  connection: string;
  protocolVersion?: number;
  agents: AgentDescriptor[];
  health: AgentHealth[];
  lines: string[];
}

export function diagnosticReport(input: DiagnosticReportInput): string {
  const healthByAgent = new Map(input.health.map((item) => [item.id, item]));
  const report = [
    "# Synchord redacted diagnostics",
    "",
    `Generated: ${input.generatedAt}`,
    `Connection: ${input.connection}`,
    `Protocol: ${input.protocolVersion === undefined ? "unknown" : `RPC v${input.protocolVersion}`}`,
    "",
    "## Agents",
    ...input.agents.map((agent) => {
      const health = healthByAgent.get(agent.id);
      const quota = health?.quotas.map((window) => `${window.label}=${window.remainingPercent ?? "unknown"}%`).join(", ") || "unknown";
      return `- ${agent.name}: ${agent.available ? "available" : "not installed"}; version=${agent.version ?? "unknown"}; path=${agent.path ? redactDiagnosticLine(agent.path) : "unknown"}; auth=${health?.auth ?? "not checked"}; method=${health?.authMethod ?? "unknown"}; subscription=${health?.subscription ?? "unknown"}; quota=${quota}`;
    }),
    "",
    "## Service diagnostics",
    ...(input.lines.length > 0 ? input.lines.slice(-MAX_DIAGNOSTIC_LINES).map(redactDiagnosticLine) : ["No service diagnostics captured."]),
    "",
    "This report excludes prompts, transcripts, native session IDs, credentials, and account identity. Redaction is defense in depth; review before sharing.",
  ].join("\n");
  return boundText(report, MAX_REPORT_CHARS);
}
