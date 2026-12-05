import { memo, useContext, useEffect, useRef, useState } from "react";
import { ActivityIndicator, Pressable, Text, View } from "react-native";
import * as Clipboard from "expo-clipboard";
import type { RenderedTurn, ToolActivity, TurnSegment } from "../../../desktop/src/sessionHydration";
import type { PlanEntry } from "../../../desktop/src/generated/PlanEntry";
import type { SkillInvocation } from "../../../desktop/src/generated/SkillInvocation";
import type { AttachmentSummary } from "../../../desktop/src/generated/AttachmentSummary";
import type { ContextMentionSummary } from "../../../desktop/src/generated/ContextMentionSummary";
import type { TurnOrigin } from "../../../desktop/src/generated/TurnOrigin";
import { agentNotice, commandOutputText } from "../../../desktop/src/agentdText";
import { formatAttachmentSize } from "../../../desktop/src/attachments";
import { reviewTextFor } from "../../../desktop/src/reviewText";
import { splitReviewRequest } from "../../../desktop/src/reviewPresentation";
import { splitTeamNote } from "../../../desktop/src/teamPresentation";
import { stepWords, verbFor } from "../../../desktop/src/stepWords";
import { answerStart, groupWork, isCompactTurn, splitAtSteered, summarizeWork, thoughtCaption, thoughtText, turnFolds, type WorkItem } from "../../../desktop/src/turnWork";
import { Icon, type IconName } from "./icons";
import { T } from "./kit";
import { Markdown } from "./markdown";
import { MessageAttachments, type RecordedScope } from "./RecordedMedia";
import { StepsSheet, type StepsPage } from "./StepsSheet";
import { TurnChanges } from "./TurnChanges";
import { AgentErrorNote, TurnRetryNote } from "./TurnNotices";
import { AGENTS, useLocale, useStrings, useText } from "./strings";
import { type, useTheme } from "./theme";
import { WorkspacePath } from "./workspacePath";

/**
 * A message's own words to the clipboard, and "Copied" for a moment after:
 * the desktop's copy of each message, which copies what was written, not
 * what was drawn (Markdown stays Markdown).
 */
function useCopy() {
  const [copied, setCopied] = useState(false), timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy = (words: string) => {
    void Clipboard.setStringAsync(words).then(() => {
      setCopied(true); clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), 2000);
    }, () => undefined);
  };
  return { copied, copy };
}

/** What the desktop copies of a message the person sent: its command or skill, then its words. */
const sentWords = (skill: SkillInvocation | undefined, words: string) => [skill ? `/${skill.name}` : "", words].filter(Boolean).join(" ");

/**
 * The person's words, led by the command or skill they were sent with, in
 * bold, as typed: the desktop's way, asked for here too. Under them, what went with them: pictures and files,
 * and Antigravity's `@` references (the desktop's `MessageReferences`).
 * A long press copies them as sent, as a message is copied on Android.
 */
function UserBubble({ children, label, skill, attachments, mentions, scope }: { children: string; label?: string; skill?: SkillInvocation;
  attachments?: AttachmentSummary[]; mentions?: ContextMentionSummary[]; scope: RecordedScope }) {
  const { colors } = useTheme(), words = useText().workbench, strings = useStrings();
  const { copied, copy } = useCopy();
  const sent = sentWords(skill, children);
  return (
    <View style={{ alignItems: "flex-end", gap: 4 }}>
      {!!label && <T variant="caption" tone="muted" style={{ paddingRight: 4 }}>{label}</T>}
      {(!!skill || !!children) && <View style={{ maxWidth: "86%", paddingHorizontal: 14, paddingVertical: 10, borderRadius: 20, borderBottomRightRadius: 6, backgroundColor: colors.bubble }}>
        {/* Text, not a control: it is held, never tapped. */}
        <Text accessibilityHint={strings.chat.holdToCopy} accessibilityActions={[{ name: "longpress", label: words.copyMessage }]}
          onAccessibilityAction={() => copy(sent)} onLongPress={() => copy(sent)} style={[type.body, { color: colors.onBubble }]}>
          {!!skill && <Text style={{ fontWeight: "600" }}>/{skill.name}</Text>}{!!skill && !!children ? " " : ""}{children}
        </Text>
      </View>}
      {copied && <T variant="caption" tone="muted" style={{ paddingRight: 4 }}>{words.copied}</T>}
      {!!attachments?.length && <View style={{ width: "86%" }}><MessageAttachments attachments={attachments} scope={scope} /></View>}
      <MessageReferences mentions={mentions} />
    </View>
  );
}

const REFERENCE_ICON: Partial<Record<ContextMentionSummary["kind"], IconName>> = { conversation: "chats", terminal: "terminal" };

/** Antigravity's `@` references a message went with: a chip each, its name and its kind, as on the desktop. */
function MessageReferences({ mentions }: { mentions?: ContextMentionSummary[] }) {
  const text = useText().fileMentions, { colors, radius } = useTheme();
  if (!mentions?.length) return null;
  return (
    <View style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "flex-end", gap: 6, maxWidth: "86%" }}>
      {mentions.map((mention) => {
        const kind = text.kinds[mention.kind] ?? mention.kind;
        const size = mention.selectionBytes ? text.selection(formatAttachmentSize(mention.selectionBytes)) : undefined;
        return (
          <View key={`${mention.kind}:${mention.id}`} accessible accessibilityLabel={[mention.label, kind, size].filter(Boolean).join(" · ")}
            style={{ flexDirection: "row", alignItems: "center", gap: 5, maxWidth: "100%", paddingHorizontal: 9, paddingVertical: 4, borderRadius: radius.sm, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.card }}>
            <Icon name={REFERENCE_ICON[mention.kind] ?? "file"} size={12} color={colors.muted} />
            <Text numberOfLines={1} style={[type.caption, { flexShrink: 1, color: colors.text, fontWeight: "600" }]}>{mention.label}</Text>
            <Text style={[type.caption, { color: colors.muted }]}>{kind}</Text>
            {!!size && <Text style={[type.caption, { color: colors.muted }]}>{size}</Text>}
          </View>
        );
      })}
    </View>
  );
}

/**
 * A thought as the desktop draws one (after
 * Claude desktop): one grey line, its first words and a chevron, with no
 * label -- every Agent's thinking is its own summary, not "the thinking
 * process"; a screen reader still hears "Thinking". A tap opens the whole in
 * the same grey, a size under the answer's, where it stands; a tap on it
 * folds it again. Thinking whose words were not given is not a line.
 */
function ThoughtLine({ texts }: { texts: string[] }) {
  const thinking = useText().workbench.thinking, { colors } = useTheme();
  const [open, setOpen] = useState(false);
  const whole = thoughtText(texts);
  if (!whole) return null;
  if (!open) {
    const first = thoughtCaption(whole) ?? "";
    return (
      <Pressable accessibilityRole="button" accessibilityState={{ expanded: false }} accessibilityLabel={[thinking, first].filter(Boolean).join(" ")} onPress={() => setOpen(true)}
        style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 4, alignSelf: "flex-start", maxWidth: "100%", paddingVertical: 4 }, pressed && { opacity: 0.6 }]}>
        <Text numberOfLines={1} style={[type.small, { flexShrink: 1, color: colors.muted }]}>{first}</Text>
        {/* Never squeezed out by a long first line. */}
        <View style={{ flexShrink: 0 }}><Icon name="chevronRight" size={14} color={colors.muted} /></View>
      </Pressable>
    );
  }
  return (
    <Pressable accessibilityRole="button" accessibilityState={{ expanded: true }} accessibilityLabel={thinking} onPress={() => setOpen(false)}
      style={{ flexDirection: "row", alignItems: "flex-start", gap: 10, paddingVertical: 4 }}>
      <View style={{ flex: 1 }}><Markdown text={whole} color={colors.muted} small /></View>
      <Icon name="chevronDown" size={14} color={colors.muted} />
    </Pressable>
  );
}

/** A running turn's thinking that has no words: that it goes on, and for how long here (the desktop's `ThinkingNow`). */
function ThinkingNow() {
  const said = useText().workbench.thinkingNow;
  const [since] = useState(() => Date.now());
  const [now, setNow] = useState(since);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 15_000);
    return () => clearInterval(timer);
  }, []);
  return <T variant="small" tone="muted">{said(Math.floor((now - since) / 60_000))}</T>;
}

function Plan({ entries, explanation }: { entries: PlanEntry[]; explanation?: string }) {
  const text = useText().timeline, { colors, radius } = useTheme();
  const done = entries.filter((entry) => entry.status === "completed").length;
  return (
    <View style={{ borderRadius: radius.md, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.card, padding: 12, gap: 8 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Icon name="plan" size={16} color={colors.text2} />
        <T variant="smallStrong" style={{ flex: 1 }}>{text.plan}</T>
        <T variant="caption" tone="muted">{text.planProgress(done, entries.length)}</T>
      </View>
      {!!explanation && <T variant="small" tone="text2">{explanation}</T>}
      {entries.map((entry, index) => {
        const finished = entry.status === "completed", dropped = entry.status === "cancelled", running = entry.status === "in_progress", failed = entry.status === "failed";
        return (
          <View key={index} style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
            <View style={{ paddingTop: 2 }}>
              <Icon name={finished ? "circleCheck" : dropped ? "circleX" : failed ? "alert" : running ? "clock" : "plan"} size={15}
                color={finished ? colors.success : failed ? colors.danger : running ? colors.text : colors.muted} />
            </View>
            <T variant="small" tone={finished || dropped ? "muted" : "text"} style={[{ flex: 1 }, (finished || dropped) && { textDecorationLine: "line-through" }]}>{entry.content}</T>
          </View>
        );
      })}
    </View>
  );
}

/**
 * What did not simply finish keeps a mark: waiting or running, failed,
 * stopped. What went well needs none (the desktop's look, chosen 2026-10-16).
 */
function StepMark({ status }: { status: ToolActivity["status"] }) {
  const text = useText().timeline, { colors } = useTheme();
  return status === "in_progress" || status === "pending" ? <ActivityIndicator size="small" color={colors.muted} />
    : status === "failed" ? <Icon name="circleX" size={16} color={colors.danger} />
      : status === "cancelled" ? <T variant="caption" tone="muted">{text.toolStatus.cancelled}</T> : null;
}

/**
 * One step on its own: what it did, and the Agent's own sentence about it
 * where it wrote one (else the command, as code, or the file). A tap opens its
 * page in the steps sheet, as Claude's phone app does.
 */
export function ToolRow({ tool, scope, readsWholeOutput }: { tool: ToolActivity; scope: RecordedScope; readsWholeOutput: boolean }) {
  const strings = useStrings(), text = useText().timeline, { colors, font } = useTheme(), workspacePath = useContext(WorkspacePath);
  const [open, setOpen] = useState(false);
  const verb = verbFor(tool, text), words = stepWords(tool, workspacePath);
  const exit = tool.detail?.type === "command" && tool.detail.exit_code !== undefined && tool.detail.exit_code !== 0 ? text.exitCode(tool.detail.exit_code) : undefined;
  return (
    <>
      <Pressable accessibilityRole="button" accessibilityLabel={`${words.text} · ${text.toolStatus[tool.status]}`} accessibilityHint={strings.tools.details}
        disabled={!tool.detail} onPress={() => setOpen(true)}
        style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 8, paddingVertical: 6 }, pressed && { opacity: 0.6 }]}>
        {!!verb && <Text style={[type.small, { color: colors.muted }]}>{verb}</Text>}
        <Text numberOfLines={1} style={[words.code ? { fontFamily: font.mono, fontSize: 12.5, lineHeight: 18 } : type.small, { flex: 1, color: words.code ? colors.text2 : colors.text }]}>{words.text}</Text>
        {!!exit && <T variant="caption" tone="danger">{exit}</T>}
        <StepMark status={tool.status} />
        {!!tool.detail && <Icon name="chevronRight" size={14} color={colors.muted} />}
      </Pressable>
      {open && <StepsSheet visible title={words.text} tools={[tool]} start={{ kind: "step", id: tool.id }} scope={scope} readsWholeOutput={readsWholeOutput} onClose={() => setOpen(false)} />}
    </>
  );
}

/**
 * A run of the Agent's steps as one line that opens (the desktop's rule,
 * `turnWork.ts`; a row for each command is long), drawn
 * as the desktop draws it, in Claude Code's desktop look: the line is what was done, counted, and opens
 * into the steps sheet; the thinking the run began with is its one quiet line
 * above, opening where it stands. While a step runs the line names that step.
 */
function Work({ items, scope, readsWholeOutput }: { items: WorkItem[]; scope: RecordedScope; readsWholeOutput: boolean }) {
  const text = useText().timeline, { colors, font } = useTheme(), workspacePath = useContext(WorkspacePath);
  const [page, setPage] = useState<StepsPage>();
  const { folded, caption, failed, cancelled, current, step, status, counts } = summarizeWork(items);
  const led = caption !== undefined;
  const tools = items.flatMap((item) => item.type === "tool" ? [item.tool] : []);
  if (!folded) return <>{items.map((item) => item.type === "tool"
    ? <ToolRow key={item.tool.id} tool={item.tool} scope={scope} readsWholeOutput={readsWholeOutput} />
    : <ThoughtLine key={item.key} texts={[item.text]} />)}</>;
  const summary = text.workCalls(counts), issues = text.explorationIssues(failed, cancelled);
  const now = current ? stepWords(current, workspacePath) : undefined;
  const thoughts = led ? items.flatMap((item) => item.type === "thought" ? [item.text] : []) : [];
  const thought = thoughts.length > 0 ? thoughtText(thoughts) || undefined : undefined;
  return (
    <View style={{ gap: 4 }}>
      {thought !== undefined && <ThoughtLine texts={thoughts} />}
      <Pressable accessibilityRole="button"
        accessibilityLabel={[now ? `${now.text} (${summary})` : summary, issues, text.toolStatus[status]].filter(Boolean).join(" · ")} onPress={() => setPage({ kind: "list" })}
        style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 6, alignSelf: "flex-start", maxWidth: "100%", paddingVertical: 6 }, pressed && { opacity: 0.6 }]}>
        <Text numberOfLines={1} style={[now?.code ? { fontFamily: font.mono, fontSize: 12.5, lineHeight: 18 } : type.small, { flexShrink: 1, color: now ? colors.text : colors.text2 }]}>{now ? now.text : summary}</Text>
        {step !== undefined && <T variant="caption" tone="muted">{text.workStep(step)}</T>}
        <Icon name="chevronRight" size={14} color={colors.muted} />
        {!!issues && <T variant="caption" tone={failed ? "danger" : "muted"}>{issues}</T>}
        <StepMark status={status} />
      </Pressable>
      {page && <StepsSheet visible title={summary} tools={tools} thought={thought} start={page} scope={scope} readsWholeOutput={readsWholeOutput} onClose={() => setPage(undefined)} />}
    </View>
  );
}

function Segment({ segment, scope, readsWholeOutput }: { segment: TurnSegment; scope: RecordedScope; readsWholeOutput: boolean }) {
  const { colors } = useTheme(), text = useText(), locale = useLocale();
  switch (segment.type) {
    // What the person sent into the turn, where it landed: the Agent's next
    // words are under it.
    case "steered": return <UserBubble label={text.workbench.steeredInto} skill={segment.skill} attachments={segment.attachments} mentions={segment.mentions} scope={scope}>{segment.prompt}</UserBubble>;
    // A command's output has no answer chunks: agentd's own is said in the reader's language.
    case "text": return <Markdown text={segment.chunks ? segment.text : commandOutputText(locale, segment.text)} />;
    case "thought": return <ThoughtLine texts={[segment.text]} />;
    case "tool": return <ToolRow tool={segment.tool} scope={scope} readsWholeOutput={readsWholeOutput} />;
    case "plan": return segment.entries.length > 0 || segment.explanation ? <Plan entries={segment.entries} explanation={segment.explanation} /> : null;
    case "notice":
      return (
        <View style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
          <Icon name={segment.level === "warning" ? "alert" : "info"} size={15} color={segment.level === "warning" ? colors.warningText : colors.muted} />
          <T variant="small" tone={segment.level === "warning" ? "warning" : "muted"} style={{ flex: 1 }} selectable>{agentNotice(locale, segment.text)}</T>
        </View>
      );
  }
}

/**
 * A finished turn's line that opens and closes what came before its answer:
 * how long the turn took, or "steps" where no time was kept (the desktop's
 * `TurnDuration`).
 */
function FoldLine({ timing, open, onToggle }: { timing: RenderedTurn["timing"]; open: boolean; onToggle(): void }) {
  const text = useText().turnDuration, { colors } = useTheme();
  const elapsed = timing?.elapsedMs;
  const known = elapsed !== undefined && Number.isFinite(elapsed) && elapsed >= 0;
  const seconds = known ? Math.floor(elapsed / 1000) : 0;
  const said = !known ? text.steps : text.elapsed(seconds === 0 ? text.lessThanSecond : text.duration(Math.floor(seconds / 3600), Math.floor(seconds % 3600 / 60), seconds % 60));
  return (
    <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} accessibilityLabel={said} onPress={onToggle}
      style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 4, alignSelf: "flex-start", paddingVertical: 4 }, pressed && { opacity: 0.6 }]}>
      <T variant="small" tone="muted">{said}</T>
      <Icon name={open ? "chevronDown" : "chevronRight"} size={14} color={colors.muted} />
    </Pressable>
  );
}

/**
 * The answer's copy under it, small and grey (the desktop's copy action on
 * the Agent's message): the turn's reply as the Agent wrote it.
 */
function CopyAnswer({ words }: { words: string }) {
  const text = useText().workbench, { colors } = useTheme();
  const { copied, copy } = useCopy();
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={text.copyMessage} onPress={() => copy(words)} hitSlop={10}
      style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 5, alignSelf: "flex-start", paddingVertical: 4 }, pressed && { opacity: 0.6 }]}>
      <Icon name={copied ? "check" : "copy"} size={15} color={colors.muted} />
      {copied && <T variant="caption" tone="muted">{text.copied}</T>}
    </Pressable>
  );
}

const ORIGIN_ICON: Record<TurnOrigin["type"], IconName> = { schedule: "clock", background_task: "clock", goal: "circleCheck", team: "bot", review: "shield", run: "workflow", agent: "bot" };

/**
 * What began a turn the person did not send, in the desktop's words: a
 * background task's end, a goal, a team's reports, a review, a schedule.
 * There is no message of the person's to show, only what prompted it: a
 * scheduled run's prompt is the task's, said small under it.
 */
function OriginNote({ origin, prompt }: { origin: TurnOrigin; prompt: string }) {
  const text = useText().workbench, scheduled = useText().scheduled, locale = useLocale(), { colors } = useTheme();
  const words = origin.type === "background_task" ? text.backgroundTurn
    : origin.type === "goal" ? text.goalTurn
      : origin.type === "team" ? text.teamTurn(origin.heads.length)
        : origin.type === "review" ? reviewTextFor(locale).returnedTurn(origin.reviewer ? AGENTS[origin.reviewer] ?? origin.reviewer : "Agent", origin.round)
          // The task's name is the desktop's to read; the phone says what it was.
          : origin.type === "schedule" ? scheduled.turn() : text.agentTurn;
  const detail = origin.type === "background_task" ? origin.summary : origin.type === "goal" ? origin.objective : origin.type === "schedule" ? prompt || undefined : undefined;
  return (
    <View accessibilityRole="text" style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
      <View style={{ paddingTop: 2 }}><Icon name={ORIGIN_ICON[origin.type]} size={14} color={colors.muted} /></View>
      <View style={{ flex: 1, gap: 2 }}>
        <T variant="small" tone="muted">{words}</T>
        {!!detail && <T variant="caption" tone="muted" selectable lines={3}>{detail}</T>}
      </View>
    </View>
  );
}

/**
 * A turn: what was asked, then the Agent's work in its own order. Once it
 * has ended on its answer, everything of the Agent's before the answer folds
 * under the turn's duration line, which opens it again; the answer, what the
 * person sent into the turn, its changes and an error stay (the desktop's
 * rule, as GPT's desktop has it, the phone's too).
 */
export const Turn = memo(function Turn({ turn, scope, readsWholeOutput, running = false }: { turn: RenderedTurn; scope: RecordedScope; readsWholeOutput: boolean; running?: boolean }) {
  const text = useText(), { colors } = useTheme();
  const parts = splitAtSteered(turn.segments);
  const answerFrom = answerStart(parts.last);
  const foldable = !running && turnFolds(turn.terminalStatus, parts, answerFrom);
  const [opened, setOpened] = useState(false);
  const folded = foldable && !opened;
  const shown = folded
    ? [...parts.before.filter((part) => part.type === "steered"), ...parts.last.slice(answerFrom)]
    : turn.segments;
  const compacting = isCompactTurn(turn);
  const compactSaid = turn.segments.some((segment) => segment.type === "notice" && segment.text === "Context compacted");
  // A lead's team note and a review request's evidence ride on the message: its words are what the person wrote.
  const words = splitReviewRequest(splitTeamNote(turn.prompt).words).brief;
  const ranTools = Boolean(turn.diff?.text) || turn.segments.some((segment) => segment.type === "tool");
  const last = turn.segments.at(-1);
  const thinkingNow = running && last?.type === "thought" && !last.text.trim();
  // A turn that ended other than on its answer says how, as the desktop's turn state does; a failure says it in its error.
  const ending = turn.terminalStatus === "cancelled" ? (turn.interrupted ? text.turnInterrupted : text.turnStatus.cancelled)
    : turn.terminalStatus === "failed" && !turn.errorMessage ? text.turnStatus.failed : undefined;
  return (
    <View style={{ gap: 12 }}>
      {turn.origin ? <OriginNote origin={turn.origin} prompt={turn.prompt} />
        : <UserBubble skill={turn.skill} attachments={turn.attachments} mentions={turn.mentions} scope={scope}
          // Sent alone on another model (`/model <model> <message>`).
          label={turn.modelForTurn ? turn.modelForTurnName ?? turn.modelForTurn : undefined}>{words.trim() ? words : ""}</UserBubble>}
      {foldable && <FoldLine timing={turn.timing} open={!folded} onToggle={() => setOpened(folded)} />}
      {groupWork(shown).map((segment) => segment.type === "work"
        ? <Work key={segment.key} items={segment.items} scope={scope} readsWholeOutput={readsWholeOutput} />
        : <Segment key={segment.key} segment={segment} scope={scope} readsWholeOutput={readsWholeOutput} />)}
      {thinkingNow && <ThinkingNow />}
      {/* A compaction says what it is doing and how it ended, as on the desktop. */}
      {compacting && (running ? <T variant="small" tone="muted">{text.workbench.compacting}</T>
        : !!turn.terminalStatus && !turn.assistantText.trim() && !compactSaid && <T variant="small" tone="muted">{turn.terminalStatus === "completed" ? text.workbench.compacted : text.workbench.compactNotDone}</T>)}
      {/* An ended turn with no words and no steps says so (the desktop's empty reply). */}
      {!running && !!turn.terminalStatus && !compacting && !turn.assistantText && !ranTools
        && <T variant="small" tone="muted">{turn.producedNothing ? text.workbench.producedNothing : text.workbench.noText}</T>}
      {/* A failure in the desktop's words, under the answer as there; a retry the Agent scheduled while it waits. */}
      {!!turn.errorMessage && !!turn.actionableError
        && <AgentErrorNote error={turn.actionableError} message={turn.errorMessage} afterReply={!!turn.assistantText.trim()} />}
      {running && !!turn.retry && <TurnRetryNote retry={turn.retry} />}
      {!running && !!turn.assistantText.trim() && <CopyAnswer words={turn.assistantText} />}
      {!running && turn.diff && <TurnChanges diff={turn.diff} />}
      {!!ending && <View style={{ flexDirection: "row", gap: 6, alignItems: "center" }}>
        <Icon name="stop" size={12} color={colors.muted} />
        <T variant="caption" tone="muted" style={{ flex: 1 }}>{ending}</T>
      </View>}
    </View>
  );
});

/**
 * Turns a rewind took out of the Agent's conversation, kept in the record:
 * one line folding the run of them where they were, in the desktop's words
 * (`RewoundTurns`); opened, they read greyed.
 */
export function RewoundTurns({ turns, scope, readsWholeOutput }: { turns: RenderedTurn[]; scope: RecordedScope; readsWholeOutput: boolean }) {
  const text = useText().rewind, { colors } = useTheme();
  const [open, setOpen] = useState(false);
  return (
    <View style={{ gap: 12 }}>
      <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} accessibilityLabel={text.rewoundTurns(turns.length)} onPress={() => setOpen(!open)}
        style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 6, alignSelf: "flex-start", maxWidth: "100%", paddingVertical: 4 }, pressed && { opacity: 0.6 }]}>
        <Icon name="rewind" size={13} color={colors.muted} />
        <T variant="small" tone="muted" style={{ flexShrink: 1 }}>{text.rewoundTurns(turns.length)}</T>
        <Icon name={open ? "chevronDown" : "chevronRight"} size={14} color={colors.muted} />
      </Pressable>
      {open && <View style={{ gap: 22, opacity: 0.55 }}>{turns.map((turn) => <Turn key={turn.turnId} turn={turn} scope={scope} readsWholeOutput={readsWholeOutput} />)}</View>}
    </View>
  );
}
