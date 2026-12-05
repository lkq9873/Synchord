import { useEffect, useState } from "react";
import { ActivityIndicator, Pressable, ScrollView, Text, View } from "react-native";
import type { PhoneState, PhoneTaskGroup, PhoneWorkflowSummary } from "../../../desktop/src/phoneContract";
import type { SessionTask } from "../../../desktop/src/generated/SessionTask";
import type { ScreenProps } from "./Conversation";
import { AgentAvatar, Icon } from "./icons";
import { Button, Card, Empty, IconButton, Input, SectionLabel, T, Tag } from "./kit";
import { Markdown } from "./markdown";
import { CodeText } from "./ToolDetails";
import { CommandStatus, LargeHeader, Note } from "./shell";
import { useLocale, useStrings, useText } from "./strings";
import { formatAttachmentSize } from "../../../desktop/src/attachments";
import { serviceMessage } from "../../../desktop/src/serviceText";
import { type, useTheme } from "./theme";
import { RunsSection } from "./Runs";
import { shortDuration, taskKind, taskState, type TaskKind, type TaskState } from "../../../desktop/src/taskPresentation";
import { shelveTasks, type ShelvedTasks } from "../../../desktop/src/taskShelf";
import { backgroundFailures } from "../../../desktop/src/backgroundWork";
import { useTaskShelf } from "../client/useTaskShelf";

export function TasksScreen({ client, forms, active, state, onOpen, onOpenRun = () => undefined }: ScreenProps & { state?: PhoneState; onOpen(sessionId: string): void; onOpenRun?(runId: string): void }) {
  const strings = useStrings(), words = useText().tasks;
  const [shelf, view] = useTaskShelf();
  const present = new Set(state?.tasks?.flatMap((group) => group.tasks?.items.flatMap((task) => [`task.message:${group.sessionId}:${task.id}`, `task.stop:${group.sessionId}:${task.id}`]) ?? []) ?? []);
  for (const run of state?.workflows.runs ?? []) present.add(`workflow.stop:${run.id}`);
  const unresolved = forms.unresolved().filter((entry) => /^(task\.|workflow\.)/.test(entry.key) && !present.has(entry.key));
  // The failures looked at before this visit: the rest stay on top while the page is shown.
  const [seenBefore, setSeenBefore] = useState(view.loaded ? view.seen : undefined);
  useEffect(() => { if (view.loaded && !seenBefore) setSeenBefore(view.seen); }, [view.loaded, view.seen, seenBefore]);
  // At hand on top, the rest under Completed, as the desktop's Background view
  // lists them (`taskShelf`); a conversation with nothing to list takes no room.
  // The phone does not show the Agent's word on its tasks (`lastMessage`).
  const groups = (state?.tasks ?? []).flatMap((group) => {
    if (!group.tasks) return [];
    const tasks = { ...group.tasks, lastMessage: undefined };
    const raised = new Set(backgroundFailures(tasks, undefined).filter((key) => !seenBefore?.[group.sessionId]?.includes(key)));
    const shelved = shelveTasks(tasks, { observed: tasks.observing, raised, cleared: new Set(view.cleared[group.sessionId] ?? []) });
    return shelved.empty ? [] : [{ group, shelved }];
  });
  useEffect(() => {
    if (!view.loaded) return;
    for (const { group, shelved } of groups) {
      if (!view.folded.has(group.sessionId)) shelf.see(group.sessionId, backgroundFailures(group.tasks ?? undefined, undefined));
      if (shelved.returned.length) shelf.restore(group.sessionId, shelved.returned);
    }
  });
  const clearable = groups.filter(({ shelved }) => shelved.clearable.length);
  const nothing = active && !!state?.tasks && !groups.length
    && state.workflows.observing && !state.workflows.runs.length && !unresolved.length && !state.runs?.runs.length;
  return (
    <ScrollView contentContainerStyle={{ paddingBottom: 24 }} keyboardShouldPersistTaps="handled">
      {/* Within the title's line, so the page stays put as the button comes and goes. */}
      <LargeHeader title={strings.tasks.title} actions={view.loaded && clearable.length > 0
        ? <View style={{ marginVertical: -3 }}><IconButton icon="trash" label={words.clearCompleted} onPress={() => shelf.clear(Object.fromEntries(clearable.map(({ group, shelved }) => [group.sessionId, shelved.clearable])))} /></View>
        : undefined} />
      <View style={{ paddingHorizontal: 14, gap: 12 }}>
        <RunsSection state={state} features={client.snapshot().features} onOpenRun={onOpenRun} />
        {state?.tasks === null && <Note icon="alert">{strings.tasks.unavailable}</Note>}
        {groups.map(({ group, shelved }) => <TaskGroup key={group.sessionId} {...{ client, forms, active, group, shelved, onOpen }}
          folded={view.folded.has(group.sessionId)} completedOpen={view.completedOpen.has(group.sessionId)}
          onFold={() => shelf.toggleGroup(group.sessionId)} onCompleted={() => shelf.toggleCompleted(group.sessionId)} />)}
        {unresolved.length > 0 && <SectionLabel>{strings.tasks.unconfirmed}</SectionLabel>}
        {unresolved.map((entry) => <Card key={entry.key}><CommandStatus formKey={entry.key} forms={forms} active={active} /></Card>)}
        <Workflows {...{ client, forms, active }} workflows={state?.workflows} onOpen={onOpen} catalog={state?.catalog?.sessions ?? []} />
        {nothing && <Empty icon="tasks" title={strings.tasks.empty} body={strings.tasks.emptyBody} />}
      </View>
    </ScrollView>
  );
}

/**
 * One conversation's tasks: its header folds the group, and its arrow opens
 * the conversation. What is at hand is listed; what finished is folded under
 * Completed (after Claude's desktop).
 */
function TaskGroup({ client, forms, active, group, shelved, folded, completedOpen, onFold, onCompleted, onOpen }: ScreenProps & {
  group: PhoneTaskGroup; shelved: ShelvedTasks; folded: boolean; completedOpen: boolean; onFold(): void; onCompleted(): void; onOpen(sessionId: string): void;
}) {
  const strings = useStrings(), words = useText().tasks, { colors, radius } = useTheme();
  const session = client.snapshot().state?.catalog?.sessions.find((entry) => entry.sessionId === group.sessionId);
  const title = session?.title || strings.common.untitled;
  const running = shelved.atHand.filter((task) => shelved.live.has(task.id)).length;
  const list = (tasks: SessionTask[]) => (
    <View style={{ backgroundColor: colors.card, borderRadius: radius.lg, borderWidth: 1, borderColor: colors.line, overflow: "hidden" }}>
      {tasks.map((task, index) => <TaskRow key={task.id} {...{ client, forms, active, group, task }} first={index === 0} live={!!session?.live} running={shelved.live.has(task.id)} />)}
    </View>
  );
  return (
    <View style={{ gap: 8 }}>
      <View style={{ flexDirection: "row", alignItems: "center", paddingTop: 6 }}>
        <Pressable accessibilityRole="button" accessibilityLabel={title} accessibilityState={{ expanded: !folded }} onPress={onFold}
          style={{ flex: 1, minWidth: 0, minHeight: 36, flexDirection: "row", alignItems: "center", gap: 8, paddingLeft: 2 }}>
          <Icon name={folded ? "chevronRight" : "chevronDown"} size={14} color={colors.muted} />
          <AgentAvatar agent={session?.agent ?? ""} size={26} />
          <T variant="smallStrong" lines={1} style={{ flex: 1, marginLeft: 2 }}>{title}</T>
          {running > 0 && <T variant="caption" tone="muted">{strings.tasks.runningCount(running)}</T>}
        </Pressable>
        <Pressable accessibilityRole="button" accessibilityLabel={strings.common.openConversation} onPress={() => onOpen(group.sessionId)} hitSlop={4}
          style={{ width: 36, height: 36, alignItems: "center", justifyContent: "center" }}>
          <Icon name="chevronRight" size={16} color={colors.muted} />
        </Pressable>
      </View>
      {!folded && <>
        {!group.tasks?.observing && <Note icon="info">{strings.tasks.notObserved}</Note>}
        {!!group.tasks?.observationError && <Note icon="alert" tone="danger">{group.tasks.observationError}</Note>}
        {shelved.atHand.length > 0 && list(shelved.atHand)}
        {shelved.finished.length > 0 && (
          <Pressable accessibilityRole="button" accessibilityLabel={words.completed(shelved.finished.length)} accessibilityState={{ expanded: completedOpen }} onPress={onCompleted}
            style={{ flexDirection: "row", alignItems: "center", gap: 6, alignSelf: "flex-start", minHeight: 32, paddingHorizontal: 4 }}>
            <T variant="smallStrong" tone="muted">{words.completed(shelved.finished.length)}</T>
            <Icon name={completedOpen ? "chevronDown" : "chevronRight"} size={14} color={colors.muted} />
          </Pressable>
        )}
        {completedOpen && shelved.finished.length > 0 && list(shelved.finished)}
      </>}
    </View>
  );
}

/** A task's state at a glance: what it is (a subagent, a workflow) or how its command stands. */
function TaskMark({ kind, state }: { kind: TaskKind; state: TaskState }) {
  const { colors } = useTheme();
  const box = { width: 22, height: 22, borderRadius: 11, alignItems: "center" as const, justifyContent: "center" as const };
  if (kind === "subagent" || kind === "workflow" || kind === "schedule") {
    return <View style={[box, { backgroundColor: colors.raised }]}><Icon name={kind === "subagent" ? "bot" : kind === "workflow" ? "workflow" : "clock"} size={13} color={colors.text2} /></View>;
  }
  if (state === "running") return <View style={box}><ActivityIndicator size="small" color={colors.text2} /></View>;
  if (state === "done") return <View style={[box, { backgroundColor: colors.successSoft }]}><Icon name="check" size={13} color={colors.successText} strokeWidth={2.4} /></View>;
  if (state === "failed") return <View style={[box, { backgroundColor: colors.dangerSoft }]}><Icon name="x" size={13} color={colors.danger} strokeWidth={2.4} /></View>;
  if (state === "stopped") return <View style={[box, { backgroundColor: colors.raised }]}><Icon name="stop" size={11} color={colors.muted} /></View>;
  return <View style={[box, { backgroundColor: colors.raised }]}><Icon name="terminal" size={13} color={colors.muted} /></View>;
}

/**
 * One task as one row: its mark, its name, its command in a quiet mono line
 * (or a subagent's model), and on the right how long it took or how it
 * ended. A press opens the rest -- its report, a message for it, its output
 * -- which the row keeps out of the way; a task at work keeps Stop and its
 * output in reach.
 */
function TaskRow({ client, forms, active, group, task, live, running, first }: ScreenProps & { group: PhoneTaskGroup; task: SessionTask; live: boolean; running: boolean; first: boolean }) {
  const strings = useStrings(), text = useText().tasks, omitted = useText().timeline.omitted, locale = useLocale(), { colors, font } = useTheme();
  const messageKey = `task.message:${group.sessionId}:${task.id}`, stopKey = `task.stop:${group.sessionId}:${task.id}`;
  const [open, setOpen] = useState(false);
  const [output, setOutput] = useState<{ text: string; omittedBytes?: number }>(), [error, setError] = useState<string>(), [loading, setLoading] = useState(false);
  const prompt = forms.draft(messageKey, "");
  const stopped = forms.state(stopKey)?.command?.status === "completed";
  const reply = forms.state(messageKey)?.result as { accepted?: boolean } | undefined;
  useEffect(() => { if (reply?.accepted && !forms.state(messageKey)?.pending && forms.state(messageKey)?.command?.status === "completed") forms.reset(messageKey); }, [reply, forms.state(messageKey)?.pending, forms, messageKey]);
  useEffect(() => { setOutput(undefined); setError(undefined); }, [client.generation]);
  const kind = taskKind(task), state = taskState(task, running);
  const reported = task.status ? (text.status as Record<string, string>)[task.status] ?? task.status : text.unknown;
  const send = () => { void forms.submit(messageKey, () => client.actions.prepareTaskMessage(group.sessionId, task.id, prompt)).catch(() => undefined); };
  const read = async () => {
    setLoading(true); setError(undefined);
    try { const result = await client.results(group.sessionId).task(task.id); setOutput(result.output); if (!result.output) setError(strings.tasks.noOutput); }
    catch (cause) { setError(cause instanceof Error ? serviceMessage(locale, cause.message) : strings.common.readFailed); }
    finally { setLoading(false); }
  };
  const stop = () => {
    // A subagent can resume under the same stable task id. Another explicit
    // stop after a confirmed result is a new intent, not a ledger retry.
    if (stopped) forms.reset(stopKey);
    void forms.submit(stopKey, () => client.actions.prepareTaskStop(group.sessionId, task.id)).catch(() => undefined);
  };
  const canSend = active && live && !!group.tasks?.observing && !!prompt.trim() && !forms.locked(messageKey);
  const words = strings.tasks;
  const took = task.durationMs !== undefined ? shortDuration(task.durationMs, words) : undefined;
  const meta = running ? words.running
    : state === "failed" && task.exitCode !== undefined ? words.exit(task.exitCode)
    : took ?? reported;
  const metaColor = running ? colors.text : state === "failed" ? colors.danger : colors.muted;
  const line = kind === "command" ? task.summary : [task.model, task.reasoningEffort].filter(Boolean).join(" · ") || task.summary;
  const label = task.description || task.id;
  // What it is, in words beside its mark, as the desktop's row says it.
  const kindLabel = kind === "workflow" ? text.workflow(task.workflowName ?? undefined) : kind === "subagent" ? text.subagent : kind === "schedule" ? text.schedule : undefined;
  return (
    <View style={{ borderTopWidth: first ? 0 : 1, borderTopColor: colors.line }}>
      <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ expanded: open }} onPress={() => setOpen(!open)}
        style={({ pressed }) => [{ flexDirection: "row", gap: 11, paddingHorizontal: 13, paddingVertical: 11, alignItems: "flex-start" }, pressed && { backgroundColor: colors.raised }]}>
        <View style={{ paddingTop: 1 }}><TaskMark kind={kind} state={state} /></View>
        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
          <T variant="bodyStrong" lines={open ? undefined : 1} selectable={open}>{kindLabel ? `${kindLabel} · ${label}` : label}</T>
          {!!line && <Text numberOfLines={open ? undefined : 1} selectable={open}
            style={[kind === "command" ? { fontFamily: font.mono, fontSize: 12, lineHeight: 17 } : type.small, { color: colors.muted }]}>{line}</Text>}
        </View>
        <Text style={[type.caption, { color: metaColor, paddingTop: 3 }]}>{meta}</Text>
      </Pressable>
      {(running || open) && <View style={{ paddingLeft: 46, paddingRight: 13, paddingBottom: 12, gap: 10 }}>
        <View style={{ flexDirection: "row", gap: 16, flexWrap: "wrap" }}>
          {running && <Button small variant="text" icon="stop" label={stopped ? strings.tasks.stopAgain : strings.tasks.stop} disabled={!active || !live || forms.locked(stopKey)} onPress={stop} />}
          <Button small variant="text" icon="terminal" label={loading ? strings.tasks.reading : strings.tasks.readOutput} disabled={!active || loading} onPress={() => { void read(); }} />
        </View>
        <CommandStatus formKey={stopKey} forms={forms} active={active} />
        {!!error && <Note icon="alert" tone={output ? "danger" : "muted"}>{error}</Note>}
        {output && <CodeText text={output.text} />}
        {output?.omittedBytes !== undefined && <Note>{omitted(formatAttachmentSize(output.omittedBytes))}</Note>}
        {open && <>
          {!!task.error && <Note icon="alert" tone="danger">{task.error}</Note>}
          {!!task.report?.text.trim() && <TaskReport report={task.report} />}
          {task.acceptsMessages && (
            <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 6 }}>
              <View style={{ flex: 1 }}>
                <Input accessibilityLabel={strings.tasks.message} placeholder={strings.tasks.messagePlaceholder} value={prompt} multiline editable={!forms.locked(messageKey)}
                  onChangeText={(value) => forms.edit(messageKey, value)} style={{ minHeight: 42, maxHeight: 120 }} />
              </View>
              <IconButton icon="send" tone="primary" label={strings.tasks.sendToSubagent} disabled={!canSend} onPress={send} />
            </View>
          )}
          <CommandStatus formKey={messageKey} forms={forms} active={active} />
          <T variant="caption" tone="muted">{[reported, task.exitCode !== undefined ? text.exitCode(task.exitCode) : undefined, took, task.cwd ? `${text.directory}${task.cwd}` : undefined,
            task.usage ? text.usage(task.usage.tokens, task.usage.toolCalls, task.usage.durationMs) : undefined].filter(Boolean).join(" · ")}</T>
        </>}
      </View>}
    </View>
  );
}

/**
 * A finished subagent's own closing words, whole (the desktop's "Its final
 * report"; an Antigravity team's report never reaches the conversation).
 */
function TaskReport({ report }: { report: NonNullable<SessionTask["report"]> }) {
  const strings = useStrings(), text = useText().tasks, omitted = useText().timeline.omitted, { colors } = useTheme();
  const [open, setOpen] = useState(false);
  return (
    <View style={{ gap: 6 }}>
      <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} accessibilityLabel={text.finalReport} onPress={() => setOpen(!open)}
        style={{ flexDirection: "row", alignItems: "center", gap: 6, alignSelf: "flex-start", paddingVertical: 2 }}>
        <Icon name="file" size={15} color={colors.muted} />
        <T variant="small" tone="text2">{text.finalReport}</T>
        <Icon name={open ? "chevronDown" : "chevronRight"} size={14} color={colors.muted} />
      </Pressable>
      {open && <View style={{ borderLeftWidth: 2, borderLeftColor: colors.line, paddingLeft: 10 }}><Markdown text={report.text} /></View>}
      {open && !!report.omittedBytes && <Note>{omitted(formatAttachmentSize(report.omittedBytes))}</Note>}
    </View>
  );
}

function Workflows({ client, forms, active, workflows, onOpen, catalog }: ScreenProps & { workflows?: PhoneState["workflows"]; onOpen(sessionId: string): void; catalog: Array<{ sessionId: string; title: string }> }) {
  const strings = useStrings(), text = useText();
  if (!workflows) return null;
  const runs = [...workflows.runs].sort((a, b) => Number(b.canStop) - Number(a.canStop) || b.updatedAtUnixMs - a.updatedAtUnixMs);
  if (!runs.length && workflows.observing) return null;
  return (
    <View style={{ gap: 8 }}>
      <SectionLabel>{strings.tasks.workflows}</SectionLabel>
      {!workflows.observing && <Note icon="info">{workflows.unavailableReason ?? strings.tasks.workflowsUnpublished}</Note>}
      {runs.length > 0 && <Note>{workflows.observing ? text.phone.workflows.hint : text.phone.workflows.unobserved}</Note>}
      {runs.map((run) => <WorkflowCard key={run.id} {...{ client, forms, active, run, onOpen, catalog }} revision={workflows.revision} observing={workflows.observing} />)}
    </View>
  );
}

function WorkflowCard({ client, forms, active, run, revision, observing, onOpen, catalog }: ScreenProps & {
  run: PhoneWorkflowSummary; revision: number; observing: boolean; onOpen(sessionId: string): void; catalog: Array<{ sessionId: string; title: string }>;
}) {
  const strings = useStrings(), text = useText(), key = `workflow.stop:${run.id}`;
  const locked = forms.locked(key) || forms.state(key)?.command?.status === "completed";
  const step = run.steps[run.currentStepIndex];
  const role = (r: string) => r === "implement" ? text.sequential.implement : r === "review" ? text.sequential.review : text.sequential.revise;
  const session = step && catalog.find((entry) => entry.sessionId === step.sessionId);
  return (
    <Card>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
        <Icon name="workflow" size={18} />
        <T variant="bodyStrong" style={{ flex: 1 }}>{run.name}</T>
        {step && <Tag label={text.daily.stepStates[step.status]} tone={step.status === "running" ? "run" : step.status === "failed" || step.status === "partial_failed" ? "danger" : "muted"} dot={step.status === "running"} />}
      </View>
      {step && <Note>{`${text.phone.workflows.step(run.currentStepIndex + 1, run.steps.length)} · ${role(step.role)}`}</Note>}
      {session && <Button small variant="text" icon="chats" label={session.title || strings.common.untitled} onPress={() => onOpen(session.sessionId)} />}
      {run.steps.length > 1 && (
        <View style={{ gap: 4 }}>
          {run.steps.map((entry, index) => <T key={entry.id} variant="caption" tone={index === run.currentStepIndex ? "text" : "muted"}>{`${index + 1}. ${role(entry.role)} · ${text.daily.stepStates[entry.status]}`}</T>)}
        </View>
      )}
      {run.canStop && <View style={{ flexDirection: "row" }}><Button small icon="stop" label={strings.tasks.stopWorkflow} disabled={!active || !observing || locked}
        onPress={() => { void forms.submit(key, () => client.actions.prepareWorkflowStop(run.id, revision)).catch(() => undefined); }} /></View>}
      {!run.canStop && !!run.stopReason && <Note>{run.stopReason}</Note>}
      <CommandStatus formKey={key} forms={forms} active={active} />
    </Card>
  );
}
