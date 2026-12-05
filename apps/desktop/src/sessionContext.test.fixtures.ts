import type { SessionContextReading } from "./generated/SessionContextReading";

/**
 * Readings as agentd answered `session.context` in Codex's acceptance runs of
 * 2026-10-17 (`codex-delivery-20261017b/context/live/receipt.json`): real
 * conversations, a few turns each, trimmed to the fields drawn.
 */
const empty = {
  observedAtUnixMs: 1792234007633, stale: false, unavailableReason: null, autoCompactTokens: null, autoCompactPercent: null, autoCompactEnabled: null,
  pressure: null, details: [], lastUsage: null, totalUsage: null, cost: null, creditsMicros: null, usageGroups: [], children: [],
  messageCount: null, toolCallCount: null, compactionCount: null, compaction: null, compactSupported: true, compactRefusal: null, notes: [],
} satisfies Partial<SessionContextReading>;

const used = (id: string, label: string, tokens: number | null, estimated = false) => ({ id, label, tokens, kind: "used", estimated, detail: null });

export const CLAUDE: SessionContextReading = {
  ...empty, sessionId: "ba89c8d4-8e04-4bae-9c43-dfe44233cbb6", usedTokens: 22397, windowTokens: 1000000, autoCompactTokens: 967000, autoCompactEnabled: true,
  categories: [used("system_prompt", "System prompt", 2828), used("system_tools", "System tools", 14137),
    { id: "system_tools_(deferred)", label: "System tools (deferred)", tokens: 14134, kind: "deferred", estimated: false, detail: null },
    used("skills", "Skills", 1966), used("messages", "Messages", 3466),
    { id: "autocompact_buffer", label: "Autocompact buffer", tokens: 33000, kind: "buffer", estimated: false, detail: null },
    { id: "free_space", label: "Free space", tokens: 944603, kind: "free", estimated: false, detail: null }],
  details: [{ kind: "mcp_tool", name: "mcp__claude_ai_Gmail__create_draft", tokens: 1681, detail: "claude_ai_Gmail" }, { kind: "mcp_tool", name: "mcp__claude_ai_Gmail__reply", tokens: 1828, detail: "claude_ai_Gmail" }],
};

export const GROK: SessionContextReading = {
  ...empty, sessionId: "grok", usedTokens: 18650, windowTokens: 256000, autoCompactPercent: 80, messageCount: 6, toolCallCount: 0, compactionCount: 0,
  categories: [used("Skills", "Skills", 3175), used("Workflows", "Workflows", 195)],
};

export const CODEX: SessionContextReading = {
  ...empty, sessionId: "codex", usedTokens: 11731, windowTokens: 258400,
  categories: [used("user_messages", "Your messages", 8, true), used("assistant_messages", "Replies", 1, true), used("system_and_tools", "System prompt and tools (unattributed)", 11722, true)],
  lastUsage: { input: 11726, prompt: null, cachedInput: 10240, cacheRead: null, cacheWrite: 0, output: 5, reasoning: 0, total: 11731, durationMs: null },
  totalUsage: { input: 11726, prompt: null, cachedInput: 10240, cacheRead: null, cacheWrite: 0, output: 5, reasoning: 0, total: 11731, durationMs: null },
  notes: ["Estimated from recorded text since the last observed compaction at four Unicode characters per token, scaled down to the reported occupancy when needed; the remainder is system prompt and tools. Hidden, omitted and pre-import text cannot be classified."],
};
