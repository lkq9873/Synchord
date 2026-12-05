import type { SessionEvent } from "./generated/SessionEvent";
import type { ToolText } from "./generated/ToolText";
import { conversationTurnsFromEvents, projectRenderedTurns, type RenderedTurn, type ToolActivity } from "./sessionHydration";
import { splitTeamNote } from "./teamPresentation";

interface Snippet extends ToolText { label?: string; language?: string; quote?: boolean }
interface Section { heading: string; note?: string; snippets: Snippet[]; priority: number }
interface TurnEvidence { heading: string; sections: Section[] }

const TRUNCATED = "[Source transcript truncated by Synchord for this handoff. Recent turns are prioritized; shortened text and omitted sections are marked. Copy the full session export for all recorded evidence.]";
const SHORTENED = "[Text shortened by Synchord for this handoff.]";
const bytes = (text: string) => new TextEncoder().encode(text).length;

/** Export the same latest tool, plan, diff and text projection as the timeline.
 * Only recorded evidence is used; this never reads current workspace files.
 * Thought text remains excluded, as in the original transcript export.
 */
export function sessionExportMarkdown(agentName: string, events: SessionEvent[], options: { maxBytes?: number } = {}): string {
  const conversations = conversationTurnsFromEvents(events);
  const known = new Set(conversations.map((turn) => turn.turnId));
  let activityId = "synchord-export-session-activity";
  while (events.some((event) => event.turnId === activityId)) activityId += "-";
  // Status commands and old partial journals can contain text without a start
  // event. Preserve that evidence without inventing a user prompt or identity.
  events = events.map((event) => event.turnId ? event : { ...event, turnId: activityId });
  const visible = new Set(["agent_message_chunk", "agent_message_snapshot", "command_output", "tool_call", "plan_updated", "turn_diff_updated", "turn_retry_scheduled", "turn_completed", "protocol_error"]);
  for (const event of events) {
    if (event.turnId && !known.has(event.turnId) && visible.has(event.event.type)) {
      known.add(event.turnId);
      conversations.push({ turnId: event.turnId, prompt: "[User prompt not recorded.]", attachments: [] });
    }
  }
  const first = new Map<string, number>();
  events.forEach((event, index) => { if (event.turnId && !first.has(event.turnId)) first.set(event.turnId, index); });
  conversations.sort((left, right) => (first.get(left.turnId) ?? 0) - (first.get(right.turnId) ?? 0));
  const turns = projectRenderedTurns(conversations, events);
  const byTurn = new Map<string, SessionEvent[]>();
  for (const event of events) {
    if (!event.turnId) continue;
    const rows = byTurn.get(event.turnId) ?? [];
    rows.push(event);
    byTurn.set(event.turnId, rows);
  }
  const evidence = turns.map((turn, index) => {
    const result = turnEvidence(turn, index + 1, byTurn.get(turn.turnId) ?? []);
    if (turn.turnId === activityId) result.heading = "## Session activity (no recorded turn)";
    return result;
  });
  const header = `# Synchord session export\n\nAgent: ${agentName}\n\n`;
  const bodies = evidence.map((turn) => renderTurn(turn));
  const complete = header + bodies.join("\n\n") + "\n";
  const limit = options.maxBytes;
  if (limit === undefined || bytes(complete) <= limit) return complete;

  // Reserve space for the document notice and omitted-turn count before fitting
  // any content. A long command must not erase the final answer or turn status.
  const prefix = `${header}${TRUNCATED}\n\n`;
  let remaining = Math.max(0, limit - bytes(prefix) - 100);
  const selected: string[] = [];
  for (let index = evidence.length - 1; index >= 0; index -= 1) {
    if (bytes(bodies[index]) <= remaining) {
      selected.unshift(bodies[index]);
      remaining -= bytes(bodies[index]) + 2;
    } else {
      if (selected.length === 0 || remaining >= 1024) {
        const fitted = fitTurn(evidence[index], remaining);
        if (fitted) selected.unshift(fitted);
      }
      break;
    }
  }
  const omitted = evidence.length - selected.length;
  return `${prefix}${omitted ? `[${omitted} earlier turns omitted from this handoff.]\n\n` : ""}${selected.join("\n\n")}\n`;
}

function turnEvidence(turn: RenderedTurn, ordinal: number, events: SessionEvent[]): TurnEvidence {
  const sections: Section[] = turn.origin?.type === "background_task"
    ? [{ heading: "Background task", priority: 110, snippets: [{ text: `The Agent continued on its own after a background task finished${turn.origin.summary ? `: ${turn.origin.summary}` : "."}`, quote: true }] }]
    : turn.origin?.type === "goal"
      ? [{ heading: "Goal", priority: 110, snippets: [{ text: `The Agent continued toward its goal on its own${turn.origin.objective ? `: ${turn.origin.objective}` : "."}`, quote: true }] }]
      : turn.origin?.type === "team"
        ? [{ heading: "Team reports", priority: 110, snippets: [{ text: turn.prompt || "Synchord handed the leader its members' reports.", quote: true }] }]
        : turn.origin?.type === "review"
        ? [{ heading: "Review findings", priority: 110, snippets: [{ text: turn.prompt || "Synchord returned a review's findings.", quote: true }] }]
        : turn.origin
          ? [{ heading: "Agent-begun turn", priority: 110, snippets: [{ text: "The Agent began this turn on its own.", quote: true }] }]
          : [{ heading: "User", priority: 110, snippets: [{ text: `You: ${turn.skill ? `/${turn.skill.name} ` : ""}${splitTeamNote(turn.prompt).words}`, quote: true }] }];
  const teamNote = turn.origin ? undefined : splitTeamNote(turn.prompt).note;
  if (teamNote) sections.push({ heading: "Team note Synchord added", priority: 60, snippets: [{ text: teamNote, quote: true }] });
  if (turn.skill) sections.push({
    heading: "Requested skill / command", priority: 110,
    note: "User selection; not proof of successful execution.",
    snippets: [{ text: [turn.skill.name, turn.skill.source].filter(Boolean).join(" · "), quote: true }],
  });
  if (turn.attachments.length) sections.push({
    heading: "Attachments", priority: 80, note: "Metadata only; attachment contents are not included.",
    snippets: turn.attachments.map((item) => ({ text: `${item.name} (${item.mediaType}, ${item.sizeBytes} bytes)`, language: "text" })),
  });
  if (turn.steeredPrompts.length) sections.push({ heading: "User follow-ups during this turn", priority: 110, snippets: turn.steeredPrompts.map((text, index) => ({ text: `${turn.steeredSkills?.[index] ? `/${turn.steeredSkills[index]?.name}${turn.steeredSkills[index]?.source ? ` (${turn.steeredSkills[index]?.source})` : ""} ` : ""}${text}`, quote: true })) });
  let toolIndex = 0;
  const finalText = [...turn.segments].reverse().find((segment) => segment.type === "text");
  for (const segment of turn.segments) {
    if (segment.type === "text" && segment.text) sections.push({ heading: "Agent", priority: segment === finalText ? 120 : 90, snippets: [{ text: segment.text, quote: true }] });
    if (segment.type === "tool") sections.push(toolEvidence(segment.tool, ++toolIndex));
    if (segment.type === "notice") sections.push({ heading: `Agent notice (${segment.level})`, priority: 85, snippets: [{ text: segment.text, quote: true }] });
    if (segment.type === "plan") sections.push({
      heading: "Plan (latest reported state)", priority: 80,
      snippets: [
        ...(segment.explanation ? [{ label: "Explanation", text: segment.explanation, quote: true }] : []),
        { text: segment.entries.map((entry) => `[${entry.status}] ${entry.content}`).join("\n"), language: "text" },
      ],
    });
  }
  if (turn.diff !== undefined) sections.push({
    heading: "Recorded turn changes", priority: 115,
    note: "Latest Agent-reported aggregate for this turn, not the current workspace diff.",
    snippets: [turn.diff.text || turn.diff.omittedBytes
      ? { ...turn.diff, language: "diff" }
      : { text: "The Agent reported no remaining changes for this turn.", quote: true }],
  });
  const retries = events.flatMap(({ event }) => event.type === "turn_retry_scheduled"
    ? [`Agent retry: attempt ${event.attempt} failed; next ${event.next_attempt}/${event.max_attempts}; scheduled delay ${event.delay_ms} ms. ${event.reason}`] : []);
  if (retries.length) sections.push({ heading: "Agent retries", priority: 85, snippets: [{ text: retries.join("\n"), language: "text" }] });
  if (turn.errorMessage) sections.push({ heading: "Error", priority: 125, snippets: [{ text: `Reason: ${turn.errorMessage}`, language: "text" }] });
  const completed = [...events].reverse().find(({ event }) => event.type === "turn_completed")?.event;
  if (completed?.type === "turn_completed" && completed.stop_reason && completed.stop_reason !== turn.errorMessage) {
    sections.push({ heading: "Stop reason", priority: 85, snippets: [{ text: completed.stop_reason, language: "text" }] });
  }
  const duration = turn.timing?.elapsedMs;
  return {
    heading: `## Turn ${ordinal}\n\nTurn ID: ${turn.turnId}\n\nStatus: ${turn.terminalStatus ?? "no recorded completion"}`
      + (duration !== undefined && Number.isFinite(duration) && duration >= 0 ? `\n\nRecorded duration: ${duration} ms` : ""),
    sections,
  };
}

function toolEvidence(tool: ToolActivity, ordinal: number): Section {
  const section: Section = {
    heading: `Tool ${ordinal} (${tool.status}${tool.kind ? `; ${tool.kind}` : ""})`,
    priority: tool.status === "failed" || tool.status === "cancelled" ? 105 : 60,
    snippets: [{ label: "Title", text: tool.title, language: "text" }, { label: "Tool ID", text: tool.id, language: "text" }],
  };
  const detail = tool.detail;
  if (!detail) { section.note = "Details not reported."; return section; }
  switch (detail.type) {
    case "command":
      section.note = [
        detail.exit_code !== undefined ? `Exit code: ${detail.exit_code}` : "Exit code not reported.",
        detail.duration_ms ? `Command duration: ${detail.duration_ms} ms` : "",
        detail.output === undefined ? "Output not reported." : "",
      ].filter(Boolean).join("\n\n");
      section.snippets.push({ label: "Command", text: detail.command, language: "sh" });
      if (detail.cwd !== undefined) section.snippets.push({ label: "Working directory", text: detail.cwd, language: "text" });
      if (detail.output !== undefined) section.snippets.push({ label: "Output", ...detail.output, language: "text" });
      break;
    case "file_changes":
      section.note = `${detail.changes.length} reported file changes. Per-tool patches are not added together to infer a turn diff.`;
      for (const change of detail.changes) {
        section.snippets.push({ label: `File (${change.change})`, text: change.path, language: "text" });
        if (change.movePath !== undefined) section.snippets.push({ label: "Moved to", text: change.movePath, language: "text" });
        section.snippets.push(change.diff !== undefined
          ? { label: "Reported patch or file content", ...change.diff, language: "diff" }
          : { text: "Diff not reported for this file.", quote: true });
      }
      break;
    case "mcp":
      section.snippets.push({ label: "MCP server", text: detail.server, language: "text" }, { label: "MCP tool", text: detail.tool, language: "text" });
      if (detail.arguments !== undefined) section.snippets.push({ label: "Arguments", ...detail.arguments, language: "text" });
      if (detail.result !== undefined) section.snippets.push({ label: "Result", ...detail.result, language: "text" });
      if (detail.error !== undefined) section.snippets.push({ label: "MCP error", text: detail.error, language: "text" });
      break;
    case "text":
      if (detail.input !== undefined) section.snippets.push({ label: "Input", ...detail.input, language: "text" });
      if (detail.output !== undefined) section.snippets.push({ label: "Output", ...detail.output, language: "text" });
      break;
    case "generated_media":
      section.note = `Generated ${detail.media}.`;
      if (detail.prompt !== undefined) section.snippets.push({ label: "Asked for", text: detail.prompt, quote: true });
      if (detail.path !== undefined) section.snippets.push({ label: "Saved to", text: detail.path, language: "text" });
      break;
    case "artifact":
      section.note = detail.review ? `Document for review: ${detail.name}.` : `Document: ${detail.name}.`;
      if (detail.summary !== undefined) section.snippets.push({ label: "What it is", text: detail.summary, quote: true });
      if (detail.path !== undefined) section.snippets.push({ label: "Kept at", text: detail.path, language: "text" });
      if (detail.content !== undefined) section.snippets.push({ label: "Document", ...detail.content, language: "markdown" });
      break;
    case "auto_review":
      section.note = [
        `Automatic review: ${detail.outcome ?? "not decided"}.`,
        detail.risk ? `Risk: ${detail.risk}.` : "",
        detail.authorization ? `Authorization by the user: ${detail.authorization}.` : "",
        detail.allowed ? "The user allowed one more attempt." : "",
      ].filter(Boolean).join("\n\n");
      section.snippets.push({ label: "Reviewed action", text: detail.action, language: "text" });
      if (detail.rationale !== undefined) section.snippets.push({ label: "Reviewer's reasons", text: detail.rationale, quote: true });
      break;
  }
  if ((detail.type === "mcp" || detail.type === "text" || detail.type === "generated_media") && detail.images?.length) {
    section.snippets.push({ label: "Tool images (metadata only)", language: "text",
      text: "Image bytes are not included in this export or handoff; the receiving Agent has not been given these images.\n"
        + detail.images.map((image) => image.type === "stored"
          ? `Stored in the source session: ${image.imageId} (${image.mimeType}, ${image.byteLen} bytes).`
          : `${image.count} image(s) unavailable: ${image.reason}.`).join("\n"),
    });
  }
  return section;
}

function renderTurn(turn: TurnEvidence, textLimit = Infinity, sections = turn.sections): string {
  const omitted = turn.sections.length - sections.length;
  return [turn.heading, ...(omitted ? [`[${omitted} evidence sections omitted from this handoff.]`] : []),
    ...sections.map((section) => renderSection(section, textLimit))].join("\n\n");
}

function renderSection(section: Section, textLimit: number): string {
  return [`### ${section.heading}`, ...(section.note ? [section.note] : []), ...section.snippets.map((snippet) => {
    const text = excerpt(snippet.text, textLimit);
    // Quote prose to keep source headings separate from export metadata. Fence
    // tool data with a delimiter that its arbitrary output cannot close.
    const body = snippet.quote ? text.split("\n").map((line) => `> ${line}`).join("\n") : fenced(text, snippet.language ?? "text");
    return [snippet.label ? `${snippet.label}:` : "", body,
      snippet.omittedBytes ? `[${snippet.omittedBytes} UTF-8 bytes omitted by the Agent adapter before recording.]` : "",
    ].filter(Boolean).join("\n\n");
  })].join("\n\n");
}

function fenced(text: string, language: string): string {
  const longest = (char: string) => {
    let length = 2;
    for (const match of text.matchAll(new RegExp(`${char}+`, "g"))) length = Math.max(length, match[0].length);
    return length;
  };
  const ticks = longest("`");
  const tildes = longest("~");
  const fence = (ticks <= tildes ? "`" : "~").repeat(Math.min(ticks, tildes) + 1);
  return `${fence}${language}\n${text}\n${fence}`;
}

/** Head and tail preserve both invocation context and the last failure/result. */
function excerpt(text: string, limit: number): string {
  if (text.length <= limit) return text;
  const head = Math.ceil(limit / 2);
  const tail = Math.floor(limit / 2);
  return `${text.slice(0, head).replace(/[\uD800-\uDBFF]$/, "")}\n${SHORTENED}\n${tail ? text.slice(-tail).replace(/^[\uDC00-\uDFFF]/, "") : ""}`;
}

function fitTurn(turn: TurnEvidence, limit: number): string | undefined {
  // Keep results, failure status and recorded changes ahead of routine calls if
  // even the headings of a very busy turn cannot all fit. Preserve display order.
  let available = limit - bytes(turn.heading) - 100;
  const selected = new Set<Section>();
  const priority = turn.sections.map((section, index) => ({ section, index }))
    .sort((a, b) => b.section.priority - a.section.priority || b.index - a.index);
  for (const { section } of priority) {
    const size = bytes(renderSection(section, 256)) + 2;
    if (size <= available) { selected.add(section); available -= size; }
  }
  const sections = turn.sections.filter((section) => selected.has(section));
  if (sections.length === 0) return undefined;
  let low = 256;
  let high = limit;
  let result = renderTurn(turn, 256, sections);
  if (bytes(result) > limit) return undefined;
  while (low <= high) {
    const middle = Math.floor((low + high) / 2);
    const candidate = renderTurn(turn, middle, sections);
    if (bytes(candidate) <= limit) { result = candidate; low = middle + 1; }
    else high = middle - 1;
  }
  return result;
}
