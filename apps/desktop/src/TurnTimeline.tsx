import { TaskAction } from "./SessionTasksStrip";
import { AutoReviewRow } from "./AutoReviewRow";
import { ArtifactRow } from "./ArtifactRow";
import { GeneratedMediaRow } from "./GeneratedMediaRow";
import { agentNotice, commandOutputText } from "./agentdText";
import { useContext, useEffect, useId, useLayoutEffect, useRef, useState, type MouseEvent, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { TranscriptViewContext } from "./transcriptViews";

import { isNearConversationBottom } from "./conversationScroll";
import { DiffContent } from "./DiffContent";
import { ToolImages } from "./ToolImages";
import { languageForPath } from "./highlight";
import { Icon, type IconName } from "./Icon";
import { useLocale, useUiText } from "./locale";
import { RichMessage } from "./RichMessage";
import { callAgentd } from "./rpc";
import { StateMark, type MarkState } from "./stateMarks";
import type { NoticeLevel } from "./generated/NoticeLevel";
import type { PlanEntry } from "./generated/PlanEntry";
import type { ToolCallStatus } from "./generated/ToolCallStatus";
import type { ToolFileChange } from "./generated/ToolFileChange";
import type { ToolKind } from "./generated/ToolKind";
import type { ToolOutputPage } from "./generated/ToolOutputPage";
import type { ToolText } from "./generated/ToolText";
import type { ToolActivity, TurnSegment } from "./sessionHydration";
import type { UiText } from "./i18n";
import type { WorkspaceReference } from "./workspaceReferences";
import type { GitOperation } from "./generated/GitOperation";
import { parseTurnDiff } from "./turnDiff";
import { groupWork, summarizeWork, thoughtCaption, thoughtText, type WorkItem } from "./turnWork";
import type { TranscriptView } from "./desktopSettings";
import { displayCommand } from "./shellDisplay";
import { highlightCommand } from "./commandHighlight";
import { AnswerPassage } from "./FeedbackUi";
import { displayPath, stepWords, verbFor, workspaceRelative } from "./stepWords";

export { displayCommand };

type TimelineText = UiText["timeline"];

interface TimelineProps {
  taskControls?: import("./SessionTasksStrip").TaskControls;
  /**
   * Send the person's reply in this conversation, from a row that asks for
   * one. Given only to the latest turn once it has ended.
   */
  onReply?: (text: string) => void;
  sessionId?: string;
  onOpenReference: (reference: WorkspaceReference) => void;
  workspacePath: string;
  /** The ended turn whose answer takes feedback on a passage; absent while it runs. */
  feedbackTurnId?: string;
  /** This part ends a turn still running: a thought with no words yet says it is going on. */
  running?: boolean;
  /** How much of the work shows (Settings › Appearance, or the conversation's menu); thinking when absent. */
  view?: TranscriptView;
}

/**
 * A turn in the order the Agent worked: reasoning, commands and their output,
 * file edits with their diffs, plan progress and prose, as each happened.
 */
export function TurnTimeline({ segments, ...given }: TimelineProps & { segments: TurnSegment[] }) {
  const text = useUiText();
  const locale = useLocale();
  // The conversation's view, else the window's default (transcriptViews.ts).
  const shown = useContext(TranscriptViewContext);
  const props = { ...given, view: given.view ?? shown };
  // Thinking that comes without its words (Claude Code before it was asked
  // for summaries) still says it goes on, and for how long, rather than a
  // running turn showing nothing for minutes.
  const last = segments.at(-1);
  const thinkingNow = Boolean(props.running && last?.type === "thought" && !last.text.trim());
  return <>{groupWork(segments).map((segment) => {
    switch (segment.type) {
      case "work":
        return <WorkView key={segment.key} items={segment.items} {...props} />;
      case "text":
        return props.feedbackTurnId && segment.chunks
          ? <AnswerPassage chunks={segment.chunks} key={segment.key} source={segment.text} turnId={props.feedbackTurnId}>
            <RichMessage onOpenReference={props.onOpenReference} sourcePositions workspacePath={props.workspacePath}>{segment.text}</RichMessage>
          </AnswerPassage>
          // A command's output has no answer chunks: agentd's own is said in the reader's language.
          : <RichMessage key={segment.key} onOpenReference={props.onOpenReference} workspacePath={props.workspacePath}>{segment.chunks ? segment.text : commandOutputText(locale, segment.text)}</RichMessage>;
      case "thought":
        return <ThoughtView key={segment.key} segment={segment} {...props} />;
      case "tool":
        return <ToolActivityView key={segment.key} tool={segment.tool} {...props} />;
      case "plan":
        return segment.entries.length > 0 || segment.explanation
          ? <PlanView entries={segment.entries} explanation={segment.explanation} key={segment.key} />
          : null;
      case "notice":
        return <NoticeView key={segment.key} level={segment.level} text={segment.text} />;
      // The person's own words are a message of theirs, which the
      // conversation draws between the Agent's parts.
      case "steered":
        return null;
    }
  })}{thinkingNow && last && <ThinkingNow key={`thinking:${last.key}`} />}</>;
}

/** A running turn's thinking that has no words: that it goes on, and for how long here. */
function ThinkingNow() {
  const said = useUiText().workbench.thinkingNow;
  const [since] = useState(() => Date.now());
  const [now, setNow] = useState(since);
  useEffect(() => {
    const timer = globalThis.setInterval(() => setNow(Date.now()), 15_000);
    return () => globalThis.clearInterval(timer);
  }, []);
  return <div className="quiet-thought thinking-now" role="status">
    <span className="quiet-thought-line"><span className="quiet-thought-label">{said(Math.floor((now - since) / 60_000))}</span></span>
  </div>;
}

/**
 * A thought as Claude desktop draws one (E from each
 * Agent's own turns): one grey line at the answer's left edge,
 * its first words and a chevron after them, with no label -- every Agent's
 * thinking is its own summary, not "the thinking process"; opened, the
 * whole in the same grey, a size under the answer's, the chevron at its
 * right. The view decides where it starts: hidden in Normal, one line in
 * Thinking, open in Verbose.
 */
function ThoughtLine({ texts, onOpenReference, workspacePath, view = "thinking" }: TimelineProps & { texts: string[] }) {
  const thinking = useUiText().workbench.thinking;
  const [open, setOpen] = useState(view === "verbose");
  // Another view chosen: each thought starts as that view does.
  useEffect(() => setOpen(view === "verbose"), [view]);
  const whole = thoughtText(texts);
  // Nothing to open: thinking whose words were not given is not a line.
  if (!whole || view === "normal") return null;
  if (!open) {
    const first = thoughtCaption(whole);
    return <div className="quiet-thought" data-open="false">
      <button aria-expanded="false" className="quiet-thought-line" onClick={() => setOpen(true)} title={first} type="button">
        <span className="visually-hidden">{thinking}</span>
        <span className="quiet-thought-first">{first}</span>
        <Icon name="chevron" size={12} />
      </button>
    </div>;
  }
  return <OpenThought label={thinking} onFold={() => setOpen(false)} onOpenReference={onOpenReference} text={whole} workspacePath={workspacePath} />;
}

/** What a click on an opened thought leaves to itself: a link, a file's name, a copy button. */
const THOUGHT_CONTROLS = "a, button, summary, input, select, textarea, label, [role=button], [role=link]";
/** Long enough for a double click's second press to arrive, which selects a word and folds nothing. */
const THOUGHT_FOLD_WAIT_MS = 220;
const textSelected = () => globalThis.getSelection?.()?.isCollapsed === false;

/**
 * An opened thought folds back from anywhere on it (going to the chevron at the far right each time was too much). Reading it
 * closely stays possible: text being selected, by dragging or by a double
 * click, and a click that only clears a selection, fold nothing. The chevron
 * stays for the keyboard.
 */
function OpenThought({ label, onFold, onOpenReference, text, workspacePath }: Pick<TimelineProps, "onOpenReference" | "workspacePath"> & { label: string; onFold: () => void; text: string }) {
  const root = useRef<HTMLDivElement>(null);
  const waiting = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const selectedAtPress = useRef(false);
  useEffect(() => () => clearTimeout(waiting.current), []);
  const fold = () => {
    const thought = root.current;
    const scroller = thought?.closest<HTMLElement>(".conversation-scroll");
    if (!thought || !scroller) { onFold(); return; }
    // Folded from the middle of a long thought, its line is above the view:
    // the reader is brought to it, not left among whatever moved up instead.
    const edge = Number.parseFloat(getComputedStyle(scroller).scrollPaddingTop) || 0;
    const top = thought.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
    const line = scroller.scrollTop + top - edge;
    flushSync(onFold);
    if (top < edge) scroller.scrollTop = line;
  };
  const press = () => {
    clearTimeout(waiting.current);
    selectedAtPress.current = textSelected();
  };
  const click = (event: MouseEvent<HTMLDivElement>) => {
    if (event.detail > 1 || selectedAtPress.current || textSelected()) return;
    if ((event.target as Element).closest(THOUGHT_CONTROLS)) return;
    waiting.current = setTimeout(fold, THOUGHT_FOLD_WAIT_MS);
  };
  return <div className="quiet-thought" data-open="true" onClick={click} onMouseDown={press} ref={root}>
    <div className="quiet-thought-body"><RichMessage onOpenReference={onOpenReference} workspacePath={workspacePath}>{text}</RichMessage></div>
    <button aria-expanded="true" aria-label={label} className="quiet-thought-fold" onClick={fold} title={label} type="button">
      <Icon name="chevron" size={12} />
    </button>
  </div>;
}

function ThoughtView({ segment, ...props }: TimelineProps & { segment: Extract<TurnSegment, { type: "thought" }> }) {
  return <ThoughtLine texts={[segment.text]} {...props} />;
}

/**
 * A run of an Agent's steps as one row that opens (`turnWork.ts`), drawn as
 * Claude Code's desktop draws its own: the row is what was done, counted, and opens into a card of
 * the steps; the thinking the run began with is its one quiet line above.
 */
function WorkView({ items, ...props }: TimelineProps & { items: WorkItem[] }) {
  const text = useUiText().timeline;
  const bodyId = useId();
  // Verbose opens every run of steps; another view chosen starts them as it does.
  const verbose = props.view === "verbose";
  const [expanded, setExpanded] = useState(verbose);
  useEffect(() => setExpanded(verbose), [verbose]);
  const { folded, caption, failed, cancelled, current, step, status, counts } = summarizeWork(items);
  const summary = text.workCalls(counts);
  const issues = text.explorationIssues(failed, cancelled);
  const now = current ? stepWords(current, props.workspacePath) : undefined;
  const led = caption !== undefined;
  const body = items.map((item) => item.type === "tool"
    ? <ToolActivityView key={item.tool.id} tool={item.tool} onDisclosureChange={(open) => { if (!folded) setExpanded(open); }} {...props} />
    : led ? null : <ThoughtView key={item.key} segment={item} {...props} />);
  const texts = items.flatMap((item) => item.type === "thought" ? [item.text] : []);
  return (
    <div className="tool-exploration" data-grouped={folded} data-open={folded && expanded} data-status={status}>
      {led && <ThoughtLine texts={texts} {...props} />}
      {folded && <button className="tool-exploration-row" type="button" aria-label={[now ? `${now.text} (${summary})` : summary, issues, text.toolStatus[status]].filter(Boolean).join(", ")} aria-expanded={expanded} aria-controls={bodyId} onClick={() => setExpanded(!expanded)}>
        <span className="tool-exploration-label" data-code={now?.code ?? false} data-current={Boolean(now)}>{now ? now.text : summary}</span>
        {step !== undefined && <span className="tool-exploration-step">{text.workStep(step)}</span>}
        <Icon name="chevron" size={12} />
        {issues && <span className="tool-exploration-issues" data-failed={failed > 0}>{issues}</span>}
        {/* What went well needs no mark; waiting, running, failed or stopped does. */}
        {status !== "completed" && <span className="tool-activity-status" title={text.toolStatus[status]}><StateMark state={STATUS_MARK[status]} /><span className="visually-hidden">{text.toolStatus[status]}</span></span>}
      </button>}
      <div className="tool-exploration-body" hidden={folded && !expanded} id={bodyId}>{body}</div>
    </div>
  );
}

const STATUS_MARK: Record<ToolCallStatus, MarkState> = {
  pending: "waiting",
  in_progress: "running",
  completed: "completed",
  cancelled: "cancelled",
  failed: "failed",
};

/** What each kind of tool work is drawn as: a glyph no control of the
 *  workbench also uses, so a tool row never looks like a button. */
const KIND_ICON: Record<ToolKind, IconName> = {
  execute: "prompt",
  edit: "fileEdit",
  read: "eye",
  search: "search",
  fetch: "link",
  mcp: "plug",
  agent: "agent",
  other: "wrench",
};

export function toolKindIcon(kind: ToolKind | null | undefined): IconName {
  return kind ? KIND_ICON[kind] : "wrench";
}

function ToolActivityView(props: TimelineProps & { tool: ToolActivity; onDisclosureChange?: (open: boolean) => void }) {
  // A judgement of the Agent's automatic reviewer, not a tool it ran. Only a
  // live conversation can allow a denial again.
  if (props.tool.detail?.type === "auto_review") return <AutoReviewRow detail={props.tool.detail} sessionId={props.taskControls?.sessionId} tool={props.tool} />;
  if (props.tool.detail?.type === "generated_media") return <GeneratedMediaRow detail={props.tool.detail} sessionId={props.sessionId} tool={props.tool} />;
  if (props.tool.detail?.type === "artifact") return <ArtifactRow detail={props.tool.detail} onOpenReference={props.onOpenReference} onReply={props.onReply} tool={props.tool} workspacePath={props.workspacePath} />;
  return <ToolRunView {...props} />;
}

function ToolRunView({ tool, sessionId, onOpenReference, workspacePath, onDisclosureChange, taskControls }: TimelineProps & { tool: ToolActivity; onDisclosureChange?: (open: boolean) => void }) {
  const text = useUiText().timeline;
  const imageText = useUiText().toolImages;
  const detail = tool.detail;
  const running = tool.status === "in_progress" || tool.status === "pending";
  const backgroundTask = taskControls?.inBackground?.get(tool.id);
  const [expanded, setExpanded] = useState(detail?.type === "command" && tool.kind === "execute" && running);
  // A command's output is open while it runs and closes when it ends, as in
  // Codex's app, unless the reader opened or closed it themselves. Left open,
  // every command of a long conversation stayed spread out down the page.
  const openedForRun = useRef(expanded);
  useEffect(() => {
    if (running || !openedForRun.current) return;
    openedForRun.current = false;
    setExpanded(false);
  }, [running]);
  const verb = verbFor(tool, text);
  const words = stepWords(tool, workspacePath);
  // A command with no sentence of the Agent's is its own row: quiet while
  // closed, the whole of it in colour once open, and not again below (Codex's commands were coloured, and twice).
  const commandRow = words.code && detail?.type === "command" && !detail.description;
  const summary = (
    <>
      {verb && <span className="tool-activity-verb">{verb}</span>}
      {commandRow && expanded && detail?.type === "command"
        ? <><span className="tool-activity-subject is-command" data-code dangerouslySetInnerHTML={{ __html: highlightCommand(displayCommand(detail.command)) }} /><CopyCommand command={displayCommand(detail.command)} inRow /></>
        : <span className="tool-activity-subject" data-code={words.code} title={words.text}>{words.text}</span>}
      <span className="tool-activity-meta">{(detail?.type === "mcp" || detail?.type === "text") && detail.images?.length ? imageText.count(detail.images.reduce((sum, image) => sum + (image.type === "stored" ? 1 : image.count), 0)) : metaFor(tool, text)}</span>
      {tool.status !== "completed" && <span className="tool-activity-status" title={text.toolStatus[tool.status]}><StateMark state={STATUS_MARK[tool.status]} /><span className="visually-hidden">{text.toolStatus[tool.status]}</span></span>}
      {running && taskControls?.backgroundable.has(tool.id) && <TaskAction sessionId={taskControls.sessionId} id={tool.id} action="background" label={tool.title} />}
      {running && backgroundTask && <><small className="tool-activity-background">{text.inBackground}</small><TaskAction sessionId={taskControls!.sessionId} id={backgroundTask} action="stop" label={tool.title} /></>}
    </>
  );
  if (!detail) return <div className="tool-activity" data-kind={tool.kind ?? "other"} data-status={tool.status}><div className="tool-activity-row">{summary}</div></div>;
  return (
    <details className="tool-activity" data-kind={tool.kind ?? "other"} data-status={tool.status} open={expanded} onToggle={(event) => {
      const open = event.currentTarget.open;
      setExpanded(open);
      // What this component set itself is reported by the browser too: a
      // command's output opening for its run is not the reader opening it,
      // and a run that grew around it must not come up open (a run was spread out without having been pressed).
      if (open === expanded) return;
      // The reader's own click.
      openedForRun.current = false;
      onDisclosureChange?.(open);
    }}>
      <summary className="tool-activity-row">{summary}</summary>
      <div className="tool-activity-body">
        {detail.type === "command" && <>
          {!commandRow && <div className="tool-command-block">
              <pre className="tool-command" title={detail.command}><span aria-hidden="true">$ </span><code dangerouslySetInnerHTML={{ __html: highlightCommand(displayCommand(detail.command)) }} /></pre>
              {expanded && <CopyCommand command={displayCommand(detail.command)} />}
            </div>}
          {detail.cwd && detail.cwd !== workspacePath && <small className="tool-activity-note">{text.inDirectory(detail.cwd)}</small>}
          {detail.gitOperation && <GitOperationNote operation={detail.gitOperation} />}
          {detail.output
            ? <ToolTextView follow={running && expanded} value={detail.output} />
            : <small className="tool-activity-note">{tool.status === "in_progress" || tool.status === "pending" ? text.outputPending : text.noOutput}</small>}
          {/* Muse Code pages a live conversation's output; Claude Code and Codex
              rows say when Synchord kept the whole of theirs (`outputReadable`),
              which stays readable after the conversation is closed. */}
          {!running && detail.output?.omittedBytes && (taskControls?.readsWholeOutput ? taskControls.sessionId : detail.output.outputReadable ? sessionId : undefined)
            ? <WholeOutput sessionId={(taskControls?.readsWholeOutput ? taskControls.sessionId : sessionId)!} toolCallId={tool.id} /> : null}
        </>}
        {detail.type === "file_changes" && <ul className="tool-files">{detail.changes.map((change) => (
          <FileChangeView change={change} key={`${change.path}:${change.movePath ?? ""}`} onOpenReference={onOpenReference} workspacePath={workspacePath} />
        ))}</ul>}
        {detail.type === "mcp" && <>
          {detail.arguments && <ToolTextView label={text.arguments} value={detail.arguments} />}
          {detail.result && <ToolTextView label={text.result} value={detail.result} />}
          {detail.error && <ToolTextView label={text.error} value={{ text: detail.error }} />}
        </>}
        {expanded && (detail.type === "mcp" || detail.type === "text") && detail.images?.length ? <ToolImages images={detail.images} sessionId={sessionId} /> : null}
        {/* What it was given, then what it gave back: the order says which. */}
        {detail.type === "text" && <>
          {detail.input && <ToolTextView value={detail.input} />}
          {detail.output && <ToolTextView value={detail.output} />}
        </>}
      </div>
    </details>
  );
}

/** The command as shown, onto the clipboard. */
function CopyCommand({ command, inRow = false }: { command: string; inRow?: boolean }) {
  const text = useUiText().timeline;
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1500);
    return () => window.clearTimeout(timer);
  }, [copied]);
  const label = copied ? text.commandCopied : text.copyCommand;
  return <button aria-label={label} className={`tool-command-copy${inRow ? " in-row" : ""}`} onClick={(event) => {
    // In a step's own row, a copy is not a press that closes the step.
    if (inRow) { event.preventDefault(); event.stopPropagation(); }
    void navigator.clipboard?.writeText(command).then(() => setCopied(true), () => undefined);
  }} title={label} type="button">
    <Icon name={copied ? "check" : "copy"} size={13} />
  </button>;
}

/** Whole outputs read here stop at this many bytes; the rest stays the Agent's. */
const WHOLE_OUTPUT_LIMIT = 8 * 1024 * 1024;

/**
 * A tool's whole output, where the Agent keeps more than its row shows
 * (Muse Code's stored outputs): read a page at a time on the reader's word.
 */
/**
 * What a command did in Git, as the Agent reported it (Claude Code's
 * `gitOperation`): the commit and its branch, a push, a merge or rebase, a
 * pull request and what became of it. Reported facts, not a reading of the
 * output; a pull request's address opens only when it is an https one.
 */
function GitOperationNote({ operation }: { operation: GitOperation }) {
  const text = useUiText().timeline.gitOperation;
  const parts: ReactNode[] = [];
  if (operation.commit) parts.push(<span key="commit">{text.commit[operation.commit.kind]} <code>{operation.commit.sha.slice(0, 12)}</code>{operation.commit.branch ? ` ${text.onBranch(operation.commit.branch)}` : ""}</span>);
  if (operation.push) parts.push(<span key="push">{text.pushed(operation.push.branch)}</span>);
  if (operation.branch) parts.push(<span key="branch">{text.branch[operation.branch.action]} <code>{operation.branch.ref}</code></span>);
  if (operation.pullRequest) {
    const words = text.pullRequest(operation.pullRequest.number, text.pullRequestAction[operation.pullRequest.action]);
    const url = operation.pullRequest.url;
    parts.push(<span key="pr">{url && /^https:\/\//.test(url) ? <a href={url} rel="noreferrer" target="_blank">{words}</a> : words}</span>);
  }
  if (parts.length === 0) return null;
  return <small className="tool-activity-note tool-git-operation"><strong>Git</strong>{parts}</small>;
}

function WholeOutput({ sessionId, toolCallId }: { sessionId: string; toolCallId: string }) {
  const text = useUiText().timeline;
  const [state, setState] = useState<{ reading: boolean; text?: string; cut?: boolean; error?: string }>({ reading: false });
  async function read() {
    setState({ reading: true });
    let whole = "";
    let offset = 0;
    try {
      for (;;) {
        const page = await callAgentd<ToolOutputPage>("session.readToolOutput", { sessionId, toolCallId, offset });
        whole += page.text;
        offset = page.nextOffset;
        if (page.end) { setState({ reading: false, text: whole }); return; }
        if (offset >= WHOLE_OUTPUT_LIMIT) { setState({ reading: false, text: whole, cut: true }); return; }
      }
    } catch (cause) {
      setState({ reading: false, error: cause instanceof Error ? cause.message : String(cause) });
    }
  }
  if (state.text !== undefined) return <>
    <ToolTextView label={text.wholeOutput} value={{ text: state.text }} />
    {state.cut && <small className="tool-activity-note">{text.wholeOutputCut(formatBytes(WHOLE_OUTPUT_LIMIT))}</small>}
  </>;
  return <span className="tool-whole-output">
    <button className="text-button" disabled={state.reading} onClick={() => void read()} type="button">{state.reading ? text.readingWholeOutput : text.readWholeOutput}</button>
    {state.error && <span role="alert">{state.error}</span>}
  </span>;
}

/**
 * One changed file, with its diff behind a disclosure.
 *
 * `onOpenReference` is optional because the approval dialog reuses this row and
 * has nowhere to navigate to: it is modal, and the change has not been made
 * yet. Everything else about the row is the same, which is the point -- a file
 * a user is asked to allow should not look different from one they are reading
 * about afterwards.
 */
export function FileChangeView({ change, onOpenReference, workspacePath }: Omit<TimelineProps, "onOpenReference"> & { change: ToolFileChange; onOpenReference?: (reference: WorkspaceReference) => void }) {
  const text = useUiText().timeline;
  const patch = patchFor(change);
  const stat = patch ? diffStat(patch) : undefined;
  const relative = workspaceRelative(change.path, workspacePath);
  return (
    <li>
      <details className="tool-file">
        <summary className="tool-file-row">
          <span className={`tool-file-change ${change.change}`} title={text.change[change.change]}>{text.change[change.change]}</span>
          <code>{displayPath(change.path, workspacePath)}{change.movePath && <> → {displayPath(change.movePath, workspacePath)}</>}</code>
          {stat && <span className="tool-diff-stat"><span className="added">+{stat.added}</span> <span className="removed">−{stat.removed}</span></span>}
        </summary>
        <div className="tool-file-body">
          {onOpenReference && relative && change.change !== "deleted" && <button className="text-button" onClick={() => onOpenReference({ path: relative })} type="button">{text.openFile}</button>}
          {patch ? <div className="tool-diff"><DiffContent compact language={languageForPath(change.path)} patch={patch} /></div> : <small className="tool-activity-note">{text.noDiff}</small>}
          {change.diff?.omittedBytes ? <small className="tool-activity-note">{text.omitted(formatBytes(change.diff.omittedBytes))}</small> : null}
        </div>
      </details>
    </li>
  );
}

export function ToolTextView({ label, value, follow = false }: { label?: string; value: ToolText; follow?: boolean }) {
  const text = useUiText().timeline;
  const output = useRef<HTMLPreElement>(null);
  const [following, setFollowing] = useState(true);
  const wasLive = useRef(false);
  useLayoutEffect(() => {
    if (output.current && following && (follow || wasLive.current)) output.current.scrollTop = output.current.scrollHeight;
    wasLive.current = follow;
  }, [follow, following, value.text]);
  return (
    <div className="tool-text">
      {label && <span className="tool-text-label">{label}</span>}
      <pre ref={output} onScroll={(event) => setFollowing(isNearConversationBottom(event.currentTarget, 24))}>{value.text}</pre>
      {follow && !following && <button className="tool-output-follow text-button" type="button" onClick={() => setFollowing(true)}>{text.followOutput}</button>}
      {value.omittedBytes ? <small className="tool-activity-note">{text.omitted(formatBytes(value.omittedBytes))}</small> : null}
    </div>
  );
}

/** What the Agent said about the turn besides its reply: a warning that checks take longer. */
function NoticeView({ level, text }: { level: NoticeLevel; text: string }) {
  const locale = useLocale();
  return (
    <p className="turn-notice" data-level={level} role={level === "warning" ? "status" : undefined}>
      <Icon name={level === "warning" ? "warning" : "info"} size={13} />
      <span>{agentNotice(locale, text)}</span>
    </p>
  );
}

function PlanView({ entries, explanation }: { entries: PlanEntry[]; explanation?: string }) {
  const text = useUiText().timeline;
  const done = entries.filter((entry) => entry.status === "completed").length;
  return (
    <section className="turn-plan" aria-label={text.plan}>
      <header><strong>{text.plan}</strong>{entries.length > 0 && <span>{text.planProgress(done, entries.length)}</span>}</header>
      {explanation && <p>{explanation}</p>}
      {entries.length > 0 && <ol>{entries.map((entry, index) => (
        <li className={`plan-entry ${entry.status}`} key={index}>
          <span className="plan-entry-mark" title={text.planStatus[entry.status]}><StateMark state={entry.status === "completed" ? "completed" : entry.status === "in_progress" ? "running" : entry.status === "cancelled" ? "cancelled" : entry.status === "failed" ? "failed" : "waiting"} /><span className="visually-hidden">{text.planStatus[entry.status]}</span></span>
          <span>{entry.content}</span>
        </li>
      ))}</ol>}
    </section>
  );
}

function metaFor(tool: ToolActivity, text: TimelineText): string | undefined {
  const detail = tool.detail;
  if (detail?.type === "command") {
    const parts = [
      detail.exit_code !== undefined && detail.exit_code !== 0 ? text.exitCode(detail.exit_code) : undefined,
      // Codex 0.153 reports 0 for commands it did not time.
      detail.duration_ms ? formatDuration(detail.duration_ms) : undefined,
    ].filter(Boolean);
    return parts.length > 0 ? parts.join(" · ") : undefined;
  }
  if (detail?.type === "file_changes") {
    let added = 0;
    let removed = 0;
    for (const change of detail.changes) {
      const patch = patchFor(change);
      if (!patch) continue;
      const stat = diffStat(patch);
      added += stat.added;
      removed += stat.removed;
    }
    return added + removed > 0 ? `+${added} −${removed}` : text.files(detail.changes.length);
  }
  return undefined;
}

/**
 * A unified diff for one change. Codex reports an added or deleted file as its
 * whole content rather than as a diff, so those become all-additions or
 * all-deletions under a hunk header that numbers their lines from one.
 */
export function patchFor(change: ToolFileChange): string | undefined {
  const text = change.diff?.text;
  if (!text) return undefined;
  if (/^(@@ |diff |--- |\+\+\+ )/m.test(text)) return text;
  if (change.change !== "added" && change.change !== "deleted") return text;
  const lines = text.replace(/\n$/, "").split("\n");
  const sign = change.change === "added" ? "+" : "-";
  const header = change.change === "added" ? `@@ -0,0 +1,${lines.length} @@` : `@@ -1,${lines.length} +0,0 @@`;
  return [header, ...lines.map((line) => `${sign}${line}`)].join("\n");
}

export function diffStat(patch: string): { added: number; removed: number } {
  return parseTurnDiff(patch).reduce((stat, file) => ({ added: stat.added + file.added, removed: stat.removed + file.removed }), { added: 0, removed: 0 });
}

function formatDuration(milliseconds: number): string {
  if (milliseconds < 1000) return `${milliseconds} ms`;
  const seconds = milliseconds / 1000;
  return seconds < 60 ? `${seconds.toFixed(1)} s` : `${Math.floor(seconds / 60)}m ${Math.round(seconds % 60)}s`;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
