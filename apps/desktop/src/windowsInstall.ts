import type { AgentKind } from "./generated/AgentKind";

/**
 * How each Agent is installed on Windows itself, as its vendor publishes it
 * and as it was measured.
 * Agent updates install each of them on Windows too; this is
 * the fallback said where the service's route is refused. Antigravity's
 * server is installed from Agent updates alone, and is not here.
 */
export const WINDOWS_INSTALL: Partial<Record<AgentKind, string>> = {
  claude: "irm https://claude.ai/install.ps1 | iex",
  codex: "npm install -g @openai/codex",
  grok: "irm https://x.ai/cli/install.ps1 | iex",
  muse: "irm https://dev.meta.ai/install.ps1 | iex",
};
