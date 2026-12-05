import { useCallback, useEffect, useRef, useState } from "react";

import type { ContextCategory } from "./generated/ContextCategory";
import type { SessionContextReading } from "./generated/SessionContextReading";
import type { Locale } from "./i18n";
import { callAgentd, listenAgentdNotifications } from "./rpc";

/**
 * A conversation's context, as the service reads it (`session.context`): asked for when the conversation opens and when the
 * card opens, and kept current by `session.contextChanged`, which carries the
 * whole reading when it changes. Reading it never starts the Agent or a turn.
 * (An Antigravity conversation's snapshot has no reading of its own, so until
 * the card was opened its control showed the gauge, not the ring.)
 */
export function useSessionContext(sessionId: string | undefined, connected: boolean) {
  const [reading, setReading] = useState<SessionContextReading>();
  const [failure, setFailure] = useState<string>();
  const [loading, setLoading] = useState(false);
  const generation = useRef(0);

  const read = useCallback(async () => {
    if (!sessionId || !connected) return;
    const current = ++generation.current;
    setLoading(true);
    try {
      const answer = await callAgentd<SessionContextReading>("session.context", { sessionId });
      if (generation.current === current) { setReading(answer); setFailure(undefined); }
    } catch (cause) {
      if (generation.current === current) setFailure(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (generation.current === current) setLoading(false);
    }
  }, [sessionId, connected]);

  useEffect(() => {
    setReading(undefined);
    setFailure(undefined);
    if (!sessionId || !connected) return;
    let live = true;
    let stop: (() => void) | undefined;
    void listenAgentdNotifications((event) => {
      if (event.method !== "session.contextChanged") return;
      const pushed = event.params as SessionContextReading | undefined;
      if (pushed?.sessionId === sessionId) setReading(pushed);
    }).then((unlisten) => { if (live) stop = unlisten; else unlisten(); }, () => undefined);
    void read();
    return () => { live = false; stop?.(); };
  }, [sessionId, connected, read]);

  return { reading, failure, loading, read };
}

/** Occupancy as a share of the window, where both were reported. */
export function contextShare(reading: SessionContextReading | undefined): { used: number; window: number; fraction: number } | undefined {
  const used = reading?.usedTokens;
  const window = reading?.windowTokens;
  if (used === null || used === undefined || !window || window <= 0) return undefined;
  return { used, window, fraction: Math.max(0, Math.min(1, used / window)) };
}

export interface CategoryRow {
  id: string;
  label: string;
  tokens: number | null;
  /** used, free, buffer or deferred; the remainder Synchord computes is "rest". */
  kind: string;
  estimated: boolean;
}

/**
 * The card's rows, in the order drawn: what occupies the window, then what
 * is reserved and what is free, then what loads only when used. Where an
 * Agent's own categories cover less than it reports in use, the difference
 * is a row of its own: in use, not broken down -- never spread over the rest.
 */
export function categoryRows(reading: SessionContextReading): CategoryRow[] {
  const of = (kind: string) => reading.categories.filter((category) => category.kind === kind);
  const used = of("used");
  const counted = used.reduce((sum, category) => sum + (category.tokens ?? 0), 0);
  const rows: CategoryRow[] = used.map(row);
  if (reading.usedTokens !== null && used.length > 0 && !used.some((category) => category.estimated) && reading.usedTokens - counted > 0) {
    rows.push({ id: "rest", label: "", tokens: reading.usedTokens - counted, kind: "rest", estimated: false });
  }
  return [...rows, ...of("buffer").map(row), ...of("free").map(row), ...of("deferred").map(row)];
}

function row(category: ContextCategory): CategoryRow {
  return { id: category.id, label: category.label, tokens: category.tokens, kind: category.kind, estimated: category.estimated };
}

/** Tokens left before automatic compaction, where its threshold is known and on. */
export function untilAutoCompact(reading: SessionContextReading): number | undefined {
  if (reading.autoCompactEnabled === false || reading.usedTokens === null) return undefined;
  const threshold = reading.autoCompactTokens
    ?? (reading.autoCompactPercent !== null && reading.windowTokens ? Math.round(reading.windowTokens * reading.autoCompactPercent / 100) : null);
  return threshold === null ? undefined : Math.max(0, threshold - reading.usedTokens);
}

/** Whether any part of the breakdown is Synchord's estimate rather than the Agent's count. */
export function isEstimated(reading: SessionContextReading): boolean {
  return reading.categories.some((category) => category.kind === "used" && category.estimated);
}

type Names = Readonly<Record<string, string>>;

/**
 * Each Agent's categories in the reader's language, by their stable id
 * (Claude Code's names lowercased, Grok Build's own, the estimator's and
 * Antigravity's); one not listed keeps the Agent's own label.
 */
const CATEGORY_NAMES: Readonly<Record<Exclude<Locale, "en">, Names>> = {
  "zh-Hans": {
    system_prompt: "系统提示", system_tools: "系统工具", mcp_server_instructions: "MCP 服务器说明", mcp_tools: "MCP 工具",
    "mcp_tools_(deferred)": "MCP 工具", "system_tools_(deferred)": "系统工具", skills: "技能", workflows: "工作流", messages: "消息",
    memory_files: "记忆文件", custom_agents: "自定义代理", autocompact_buffer: "自动压缩缓冲", free_space: "空闲",
    user_messages: "你的消息", assistant_messages: "回复", tool_calls: "工具调用", tool_results: "工具结果",
    subagent_results: "子代理结果", compacted_summary: "压缩摘要", system_and_tools: "系统提示和工具",
    customizations: "自定义", agent_responses: "回复", thinking: "思考", tool_definitions: "工具定义", tool_outputs: "工具输出",
  },
  ja: {
    system_prompt: "システムプロンプト", system_tools: "システムツール", mcp_server_instructions: "MCP サーバーの説明", mcp_tools: "MCP ツール",
    "mcp_tools_(deferred)": "MCP ツール", "system_tools_(deferred)": "システムツール", skills: "スキル", workflows: "ワークフロー", messages: "メッセージ",
    memory_files: "メモリーファイル", custom_agents: "カスタムエージェント", autocompact_buffer: "自動圧縮のバッファー", free_space: "空き",
    user_messages: "あなたのメッセージ", assistant_messages: "返信", tool_calls: "ツール呼び出し", tool_results: "ツールの結果",
    subagent_results: "サブエージェントの結果", compacted_summary: "圧縮の要約", system_and_tools: "システムプロンプトとツール",
    customizations: "カスタマイズ", agent_responses: "返信", thinking: "思考", tool_definitions: "ツール定義", tool_outputs: "ツールの出力",
  },
};

const key = (id: string) => id.trim().toLowerCase().replace(/\s+/g, "_");

/** A category's name in `locale`: its translation by id, else the Agent's own words. */
export function categoryName(locale: Locale, category: Pick<CategoryRow, "id" | "label">): string {
  if (locale === "en") return category.label;
  return CATEGORY_NAMES[locale][key(category.id)] ?? CATEGORY_NAMES[locale][key(category.label)] ?? category.label;
}

export { CATEGORY_NAMES };
