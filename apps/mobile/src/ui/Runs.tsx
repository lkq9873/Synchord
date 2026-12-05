import { useEffect, useState } from "react";
import { Pressable, ScrollView, View } from "react-native";
import type { PhoneFeature, PhoneRunSummary, PhoneRunView, PhoneState } from "../../../desktop/src/phoneContract";
import type { CollaborationRun } from "../../../desktop/src/generated/CollaborationRun";
import type { RunMember } from "../../../desktop/src/generated/RunMember";
import { serviceMessage } from "../../../desktop/src/serviceText";
import type { ScreenProps } from "./Conversation";
import { AgentAvatar, Icon, type IconName } from "./icons";
import { Button, Chip, Confirm, IconButton, Input, SectionLabel, Spinner, T, Tag } from "./kit";
import { Markdown } from "./markdown";
import { BarHeader, CommandStatus, folderName, Note } from "./shell";
import { AGENTS, useLocale, useStrings, type Strings } from "./strings";
import { useTheme } from "./theme";

/**
 * Collaboration on the phone: a section
 * atop the Tasks page with a row a run, those at work first; a run's page
 * with what the desktop's Collaboration tab shows -- its members and checks,
 * the judge's ranking and reasons, a gathering -- and its presses; and a
 * discussion's page like a conversation of several, its next speaker the
 * person's choice. Every state is the desktop's record; every press is the
 * desktop service's to allow.
 */

const KIND: Record<PhoneRunSummary["kind"], IconName> = { competition: "workflow", review: "refresh", discussion: "chats" };
const working = (status: string) => status === "preparing" || status === "running" || status === "judging";
const memberWorking = (status: string) => status === "preparing" || status === "running" || status === "checking";
const agentName = (agent: string) => AGENTS[agent] ?? agent;

function rowMeta(run: PhoneRunSummary, strings: Strings["runs"]): { text: string; tone: "run" | "muted" | "danger" } {
  if (run.kind === "discussion" && run.status === "running") {
    const speaker = run.members.find((member) => member.memberId === run.discussion?.speakingMemberId);
    return { text: speaker ? strings.speaking(agentName(speaker.agent)) : strings.waiting, tone: "run" };
  }
  if (run.status === "judging") return { text: strings.status.judging, tone: "run" };
  if (working(run.status)) return { text: strings.progress(run.members.filter((member) => !memberWorking(member.status)).length, run.members.length), tone: "run" };
  if (run.adoptedMemberId) return { text: strings.status.completed, tone: "muted" };
  if (run.status === "completed") return { text: strings.toAdopt, tone: "run" };
  return { text: strings.status[run.status] ?? run.status, tone: run.status === "failed" ? "danger" : "muted" };
}

function rowLine(run: PhoneRunSummary, strings: Strings["runs"]): string {
  if (run.review) return [strings.round(run.review.round, run.review.maxRounds), run.review.outcome ? (run.review.findingsLeft ? strings.left(run.review.findingsLeft) : strings.cleared) : undefined].filter(Boolean).join(" · ");
  if (run.discussion) return [run.members.map((member) => agentName(member.agent)).join("、"), strings.contributions(run.discussion.contributions)].join(" · ");
  return run.members.map((member) => `${agentName(member.agent)} ${strings.member[member.status] ?? member.status}`).join(" · ");
}

/** The Tasks page's Collaboration section: nothing on a desktop that offers none. */
export function RunsSection({ state, features, onOpenRun }: { state?: PhoneState; features?: readonly PhoneFeature[]; onOpenRun(runId: string): void }) {
  const strings = useStrings().runs, locale = useLocale(), { colors, radius } = useTheme();
  const runs = state?.runs;
  if (!features?.includes("runs") || !runs || (!runs.runs.length && runs.observing)) return null;
  return (
    <View style={{ gap: 8 }}>
      <SectionLabel>{strings.section}</SectionLabel>
      {!runs.observing && <Note icon="info">{runs.unavailableReason ? serviceMessage(locale, runs.unavailableReason) : strings.unavailable}</Note>}
      {runs.runs.length > 0 && <View style={{ backgroundColor: colors.card, borderRadius: radius.lg, borderWidth: 1, borderColor: colors.line, overflow: "hidden" }}>
        {runs.runs.map((run, index) => {
          const meta = rowMeta(run, strings);
          return (
            <Pressable key={run.runId} accessibilityRole="button" accessibilityLabel={`${strings[run.kind]} · ${run.task}`} onPress={() => onOpenRun(run.runId)}
              style={({ pressed }) => [{ flexDirection: "row", gap: 11, paddingHorizontal: 13, paddingVertical: 11, alignItems: "flex-start", borderTopWidth: index ? 1 : 0, borderTopColor: colors.line },
                pressed && { backgroundColor: colors.raised }]}>
              <View style={{ width: 26, height: 26, borderRadius: 8, backgroundColor: colors.raised, alignItems: "center", justifyContent: "center", marginTop: 1 }}>
                <Icon name={KIND[run.kind]} size={14} color={colors.text2} />
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <T variant="bodyStrong" lines={1}>{`${strings[run.kind]} · ${run.task}`}</T>
                <T variant="small" tone="muted" lines={1}>{rowLine(run, strings)}</T>
              </View>
              <T variant="caption" style={{ color: meta.tone === "run" ? colors.text : meta.tone === "danger" ? colors.danger : colors.muted, paddingTop: 3 }}>{meta.text}</T>
            </Pressable>
          );
        })}
      </View>}
    </View>
  );
}

/** A run's page: read whole from the desktop each time its summary changes. */
export function RunScreen({ client, forms, active, summary, onBack, onOpenConversation }: ScreenProps & {
  summary: PhoneRunSummary; onBack(): void; onOpenConversation(sessionId: string): void;
}) {
  const strings = useStrings(), words = strings.runs, locale = useLocale();
  const [view, setView] = useState<PhoneRunView>(), [error, setError] = useState<string>();
  useEffect(() => {
    let current = true;
    client.readRun(summary.runId).then((value) => { if (current) { setView(value); setError(undefined); } },
      (cause) => { if (current) setError(cause instanceof Error ? serviceMessage(locale, cause.message) : strings.common.readFailed); });
    return () => { current = false; };
  }, [client, client.generation, summary.runId, summary.version, locale, strings.common.readFailed]);
  const run = view?.run;
  const title = summary.kind === "discussion" ? `${words.discussion} · ${summary.task}` : summary.kind === "review" ? words.review : words.competition;
  return (
    <View style={{ flex: 1 }}>
      <BarHeader title={title} subtitle={folderName(summary.workspacePath)} onBack={onBack} backLabel={strings.common.back} />
      {!run ? <View style={{ padding: 16, gap: 10 }}>{error ? <Note icon="alert" tone="danger">{error}</Note> : <Spinner label={words.reading} />}</View>
        : summary.kind === "discussion" ? <Discussion {...{ client, forms, active, run, onOpenConversation }} />
        : <RunBody {...{ client, forms, active, run, summary, onOpenConversation }} trimmed={view!.trimmed} />}
    </View>
  );
}

function changes(member: RunMember, words: Strings["runs"]): string {
  const files = member.changes.files.length + member.changes.filesOmitted;
  if (!files) return words.noChanges;
  return words.changed(files, member.changes.files.reduce((sum, file) => sum + (file.added ?? 0), 0), member.changes.files.reduce((sum, file) => sum + (file.removed ?? 0), 0));
}

function RunBody({ client, forms, active, run, summary, trimmed, onOpenConversation }: ScreenProps & {
  run: CollaborationRun; summary: PhoneRunSummary; trimmed: boolean; onOpenConversation(sessionId: string): void;
}) {
  const strings = useStrings(), words = strings.runs, locale = useLocale(), { colors, radius } = useTheme();
  const [confirm, setConfirm] = useState<{ kind: "adopt"; member: RunMember } | { kind: "discard" }>();
  const ranking = [...(run.verdict?.ranking ?? [])].sort((a, b) => a.rank - b.rank);
  const ranked = ranking.flatMap((row) => run.members.filter((member) => member.memberId === row.memberId).map((member) => ({ member, row })));
  const rest = run.members.filter((member) => !ranking.some((row) => row.memberId === member.memberId)).map((member) => ({ member, row: undefined }));
  const rows = [...ranked, ...rest];
  const ended = !working(run.status), adoptable = ended && run.status !== "discarded" && !run.adoption;
  const press = (key: string, prepare: () => ReturnType<typeof client.actions.prepareRun>) => {
    if (forms.state(key)?.command?.status === "completed") forms.reset(key);
    void forms.submit(key, prepare).catch(() => undefined);
  };
  const keys = { stop: `run.stop:${run.runId}`, judge: `run.judge:${run.runId}`, resume: `run.resume:${run.runId}`, retry: `run.retryReview:${run.runId}`, discard: `run.discard:${run.runId}` };
  const adoptKey = (member: RunMember) => `run.adopt:${run.runId}:${member.memberId}`;
  const loop = run.reviewLoop, gathering = run.gathering;
  const first = rows[0]?.member;
  return (
    <>
      <ScrollView contentContainerStyle={{ padding: 14, gap: 12, paddingBottom: 110 }}>
        <View style={{ backgroundColor: colors.card, borderRadius: radius.lg, borderWidth: 1, borderColor: colors.line, padding: 12 }}><T>{run.task}</T></View>
        <T variant="caption" tone="muted">{[
          loop ? (loop.outcome ? (summary.review?.findingsLeft ? words.left(summary.review.findingsLeft) : words.cleared) : words.round(summary.review?.round ?? 1, loop.maxRounds)) : undefined,
          run.verdict ? (run.verdict.source === "judge" && run.judge ? words.judgedBy(agentName(run.judge.agent)) : words.rankedByChecks) : undefined,
          run.status !== "completed" ? words.status[run.status] ?? run.status : undefined,
        ].filter(Boolean).join(" · ")}</T>
        <View style={{ backgroundColor: colors.card, borderRadius: radius.lg, borderWidth: 1, borderColor: colors.line, overflow: "hidden" }}>
          {rows.map(({ member, row }, index) => (
            <View key={member.memberId} style={{ flexDirection: "row", gap: 10, padding: 12, borderTopWidth: index ? 1 : 0, borderTopColor: colors.line }}>
              <View style={{ width: 22, height: 22, borderRadius: 7, alignItems: "center", justifyContent: "center", backgroundColor: row?.rank === 1 ? colors.primary : colors.raised }}>
                <T variant="caption" style={{ fontWeight: "700" }}>{row ? String(row.rank) : "–"}</T>
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                  <AgentAvatar agent={member.selection.agent} size={18} />
                  <T variant="bodyStrong">{agentName(member.selection.agent)}</T>
                  {member.check ? <Tag label={words.check[member.check.status] ?? member.check.status} tone={member.check.status === "passed" ? "ok" : "danger"} />
                    : <Tag label={words.member[member.status] ?? member.status} tone={memberWorking(member.status) ? "run" : member.status === "failed" ? "danger" : "muted"} dot={memberWorking(member.status)} />}
                </View>
                {!!row?.reason && <T variant="small" tone="text2">{row.reason}</T>}
                <T variant="caption" tone="muted">{changes(member, words)}</T>
                {!!member.sessionId && <Button small variant="text" icon="chats" label={words.openConversation} onPress={() => onOpenConversation(member.sessionId!)} />}
              </View>
              {adoptable && member.changes.files.length + member.changes.filesOmitted > 0 && (
                <Button small variant={member === first ? "primary" : "secondary"} label={member === first ? words.adoptFirst : words.adopt} disabled={!active || forms.locked(adoptKey(member))}
                  onPress={() => setConfirm({ kind: "adopt", member })} />
              )}
            </View>
          ))}
        </View>
        {run.adoption && <Note icon="check">{words.adopted(agentName(run.members.find((member) => member.memberId === run.adoption!.memberId)?.selection.agent ?? run.adoption.memberId))}</Note>}
        {loop && loop.rounds.some((round) => round.decision?.blockingFindings.length) && (
          <View style={{ gap: 6 }}>
            <SectionLabel>{words.findings}</SectionLabel>
            {loop.rounds.map((round) => round.decision?.blockingFindings.map((finding, index) => (
              <T key={`${round.round}-${index}`} variant="small" tone="text2">{`${words.round(round.round, loop.maxRounds)} · ${finding.file}${finding.line ? `:${finding.line}` : ""} ${finding.reason}`}</T>
            )))}
          </View>
        )}
        {gathering && (
          <View style={{ gap: 6 }}>
            <SectionLabel>{gathering.gatheredAtUnixMs === null ? words.gathering(agentName(gathering.gatherer.agent)) : words.gathered(agentName(gathering.gatherer.agent))}</SectionLabel>
            {!!gathering.summary && <Markdown text={gathering.summary} />}
            {gathering.proposedMerge && <T variant="small" tone="text2">{`${words.mergeOrder}: ${gathering.proposedMerge.memberIds.map((id) => agentName(run.members.find((member) => member.memberId === id)?.selection.agent ?? id)).join(" → ")}`}</T>}
            {gathering.proposedMerge && <T variant="caption" tone="muted">{`${gathering.proposedMerge.notes} ${words.oneAtATime}`}</T>}
            {!gathering.summary && gathering.gatheredAtUnixMs !== null && !!gathering.detail && <Note icon="alert">{serviceMessage(locale, gathering.detail)}</Note>}
          </View>
        )}
        {trimmed && <Note icon="info">{words.trimmed}</Note>}
        {!!run.detail && ended && run.status !== "completed" && <Note icon="alert">{serviceMessage(locale, run.detail)}</Note>}
        {Object.values(keys).map((key) => <CommandStatus key={key} formKey={key} forms={forms} active={active} />)}
        {run.members.map((member) => <CommandStatus key={member.memberId} formKey={adoptKey(member)} forms={forms} active={active} />)}
      </ScrollView>
      <View style={{ position: "absolute", left: 0, right: 0, bottom: 0, flexDirection: "row", gap: 8, padding: 12, paddingBottom: 18, backgroundColor: colors.card, borderTopWidth: 1, borderTopColor: colors.line }}>
        {working(run.status) && run.judge && run.status === "running" && <Button grow small label={words.judge} disabled={!active || forms.locked(keys.judge)} onPress={() => press(keys.judge, () => client.actions.prepareRun("run.judge", run.runId))} />}
        {working(run.status) && <Button grow small icon="stop" label={words.stop} disabled={!active || forms.locked(keys.stop)} onPress={() => press(keys.stop, () => client.actions.prepareRun("run.stop", run.runId))} />}
        {(run.status === "stopped" || run.status === "interrupted") && <Button grow small label={words.resume} disabled={!active || forms.locked(keys.resume)} onPress={() => press(keys.resume, () => client.actions.prepareRun("run.resume", run.runId))} />}
        {loop && ended && !run.adoption && run.status !== "discarded" && (loop.outcome === "failed" || loop.outcome === "unparsed" || loop.outcome === "interrupted") && loop.rounds.length < loop.maxRounds
          && <Button grow small label={words.retryReview} disabled={!active || forms.locked(keys.retry)} onPress={() => press(keys.retry, () => client.actions.prepareRun("run.retryReview", run.runId))} />}
        {ended && run.status !== "discarded" && <Button grow small variant="text" label={words.discard} disabled={!active || forms.locked(keys.discard)} onPress={() => setConfirm({ kind: "discard" })} />}
      </View>
      <Confirm visible={!!confirm} title={confirm?.kind === "adopt" ? words.adoptTitle : words.discardTitle}
        body={confirm?.kind === "adopt" ? words.adoptBody(agentName(confirm.member.selection.agent)) : words.discardBody}
        confirmLabel={confirm?.kind === "adopt" ? words.adopt : words.discard} cancelLabel={strings.common.cancel} danger={confirm?.kind === "discard"}
        onCancel={() => setConfirm(undefined)}
        onConfirm={() => {
          if (confirm?.kind === "adopt") press(adoptKey(confirm.member), () => client.actions.prepareRunAdopt(run.runId, confirm.member.memberId));
          else press(keys.discard, () => client.actions.prepareRun("run.discard", run.runId));
          setConfirm(undefined);
        }} />
    </>
  );
}

/** A discussion like a conversation of several: the person's lines on the right, each reply under its name. */
function Discussion({ client, forms, active, run, onOpenConversation }: ScreenProps & { run: CollaborationRun; onOpenConversation(sessionId: string): void }) {
  const words = useStrings().runs, locale = useLocale(), { colors, radius } = useTheme();
  const turns = run.discussion?.turns ?? [];
  const activeRequest = run.discussion?.activeRequestId;
  const speaking = activeRequest ? turns.find((turn) => turn.requestId === activeRequest) : undefined;
  const lastSpoke = (memberId: string) => turns.reduce((at, turn) => turn.memberId === memberId ? turn.number : at, 0);
  const suggested = [...run.members].sort((a, b) => lastSpoke(a.memberId) - lastSpoke(b.memberId))[0]?.memberId;
  const [chosen, setChosen] = useState<string>();
  const speaker = chosen && run.members.some((member) => member.memberId === chosen) ? chosen : suggested;
  const key = `run.speak:${run.runId}`, stopKey = `run.stop:${run.runId}`;
  const line = forms.draft(key, "");
  const open = active && run.status === "running" && !activeRequest && !forms.locked(key);
  const bubble = (text: string, id: string) => (
    <View key={id} style={{ alignSelf: "flex-end", maxWidth: "82%", backgroundColor: colors.bubble, borderRadius: radius.lg, borderBottomRightRadius: 4, paddingHorizontal: 12, paddingVertical: 8 }}>
      <T style={{ color: colors.onBubble }}>{text}</T>
    </View>
  );
  const speak = () => {
    if (!speaker) return;
    if (forms.state(key)?.command?.status === "completed") forms.reset(key);
    void forms.submit(key, () => client.actions.prepareRunSpeak(run.runId, speaker, line)).catch(() => undefined);
  };
  // A line sent clears once its command is through, whichever render sees it finish.
  const sent = forms.state(key);
  useEffect(() => {
    if (sent?.command?.status === "completed" && !sent.pending) forms.reset(key);
  }, [forms, key, sent?.command?.status, sent?.pending]);
  return (
    <View style={{ flex: 1 }}>
      <ScrollView contentContainerStyle={{ padding: 14, gap: 14, paddingBottom: 24 }}>
        {bubble(run.task, "task")}
        {turns.map((turn) => {
          const member = run.members.find((entry) => entry.memberId === turn.memberId);
          const agent = member?.selection.agent ?? "";
          return (
            <View key={turn.requestId} style={{ gap: 6 }}>
              {!!turn.message && bubble(turn.message, `${turn.requestId}-line`)}
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <AgentAvatar agent={agent} size={18} />
                <T variant="smallStrong">{agentName(agent)}</T>
              </View>
              <View style={{ paddingLeft: 24 }}>
                {turn.reply ? <Markdown text={turn.reply} />
                  : turn.requestId === activeRequest || memberWorking(turn.status) ? <T variant="small" tone="muted">{words.thinking}</T>
                  : <T variant="small" tone="muted">{turn.detail ? serviceMessage(locale, turn.detail) : words.member[turn.status] ?? turn.status}</T>}
                {turn.replyTruncated && !!member?.sessionId && <Button small variant="text" label={words.replyCut} onPress={() => onOpenConversation(member.sessionId!)} />}
              </View>
            </View>
          );
        })}
        <CommandStatus formKey={stopKey} forms={forms} active={active} />
      </ScrollView>
      <View style={{ padding: 10, gap: 8, borderTopWidth: 1, borderTopColor: colors.line, backgroundColor: colors.card }}>
        {run.status === "running" ? <>
          <Input accessibilityLabel={words.addLine} placeholder={words.addLine} value={line} multiline editable={open} onChangeText={(value) => forms.edit(key, value)} style={{ minHeight: 42, maxHeight: 120 }} />
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <T variant="caption" tone="muted">{words.sendTo}</T>
            <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 6 }} style={{ flex: 1 }}>
              {run.members.map((member) => <Chip key={member.memberId} label={agentName(member.selection.agent)} selected={member.memberId === speaker}
                onPress={open ? () => setChosen(member.memberId) : undefined} />)}
            </ScrollView>
            {speaking ? <IconButton icon="stop" label={words.stop} disabled={!active || forms.locked(stopKey)}
              onPress={() => { if (forms.state(stopKey)?.command?.status === "completed") forms.reset(stopKey); void forms.submit(stopKey, () => client.actions.prepareRun("run.stop", run.runId, speaking.memberId)).catch(() => undefined); }} />
              : <IconButton icon="send" tone="primary" label={words.speak} disabled={!open || !speaker} onPress={speak} />}
          </View>
          <CommandStatus formKey={key} forms={forms} active={active} />
        </> : <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
          <T tone="muted" style={{ flex: 1 }}>{words.status[run.status] ?? run.status}</T>
          {(run.status === "stopped" || run.status === "interrupted") && <Button small label={words.resume} disabled={!active || forms.locked(`run.resume:${run.runId}`)}
            onPress={() => { void forms.submit(`run.resume:${run.runId}`, () => client.actions.prepareRun("run.resume", run.runId)).catch(() => undefined); }} />}
        </View>}
      </View>
    </View>
  );
}
