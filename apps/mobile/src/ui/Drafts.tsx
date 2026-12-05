import { useState } from "react";
import { View } from "react-native";
import type { PhoneSessionSummary } from "../../../desktop/src/phoneContract";
import type { ComposerBinding } from "../client/composerJournal";
import type { ComposerDraft } from "../client/photos";
import { hasControlDraft, isControl } from "../client/controlRecovery";
import { useJournalView } from "../client/useComposerJournal";
import { Banner, Button, Card, Confirm, SectionLabel, Sheet, T } from "./kit";
import { AGENTS, useStrings, type Strings } from "./strings";
import { CommandStatus, Note } from "./shell";

const unresolvedStatus = (status?: string) => !!status && ["sending", "retryable", "unknown"].includes(status);

/** Saved conversation drafts with content, and unconfirmed sends. */
export function composerRows(binding: ComposerBinding) {
  return binding.forms.rows().filter((row) => row.key.startsWith("send:")
    && (binding.forms.locked(row.key) || !!(row.draft as ComposerDraft)?.prompt || !!(row.draft as ComposerDraft)?.photos.length));
}
/** Forms with a draft or a submitted request still open (answers, stops, settings…). */
export function controlRows(binding: ComposerBinding) {
  return binding.forms.rows().filter((row) => isControl(row.key) && row.state?.command?.status !== "completed" && (hasControlDraft(row.draft) || !!row.state?.command));
}
/** How many submitted requests wait for a decision after an uncertain outcome. */
export function unresolvedCount(binding?: ComposerBinding): number {
  if (!binding) return 0;
  return [...composerRows(binding), ...controlRows(binding)].filter((row) => unresolvedStatus(row.state?.command?.status) && !row.state?.pending).length;
}

function kindOf(strings: Strings, key: string): string {
  const kinds = strings.drafts.kinds;
  return key.startsWith("approval:") ? kinds.approval : key.startsWith("input:") ? kinds.input : key.startsWith("task.message:") ? kinds.taskMessage
    : key.startsWith("task.stop:") ? kinds.taskStop : key.startsWith("workflow.stop:") ? kinds.workflowStop : key.startsWith("cancel:") ? kinds.cancel
      : key === "session.create" ? kinds.create : kinds.config;
}

/** The journal's own trouble, shown where actions are blocked by it. */
export function JournalNotice({ binding }: { binding?: ComposerBinding }) {
  const strings = useStrings(), view = useJournalView(binding);
  if (!binding || !view.problem) return null;
  const words = view.problem === "owner" ? strings.drafts.problems.owner : view.problem === "limit" ? strings.drafts.problems.limit : strings.drafts.problems.other;
  return <Banner tone="danger" icon="alert" title={words} action={{ label: strings.drafts.retry, onPress: () => { void binding.retry().catch(() => undefined); } }} />;
}

export function DraftsSheet({ binding, sessions, active, visible, onClose, onOpen, onCreate }: {
  binding?: ComposerBinding; sessions: PhoneSessionSummary[]; active: boolean; visible: boolean; onClose(): void; onOpen(id: string): void; onCreate(): void;
}) {
  const strings = useStrings(), view = useJournalView(binding);
  const [confirm, setConfirm] = useState(false), [erasing, setErasing] = useState(false);
  if (!binding) return null;
  const composers = composerRows(binding), controls = controlRows(binding);
  const erasable = !!view.problem || composers.length > 0 || binding.forms.rows().some((row) => isControl(row.key) && (hasControlDraft(row.draft) || !!row.state?.command));
  const open = (id: string) => { onClose(); onOpen(id); };
  return (
    <Sheet visible={visible} title={strings.drafts.title} onClose={onClose} closeLabel={strings.common.close}
      footer={erasable ? <Button variant="danger" icon="trash" label={strings.drafts.eraseAll} onPress={() => setConfirm(true)} /> : undefined}>
      {!view.loaded ? <Note icon="clock">{strings.drafts.checking}</Note> : view.saving ? <Note icon="clock">{strings.drafts.saving}</Note>
        : !view.problem ? <Note icon="shield">{strings.drafts.saved}</Note> : null}
      <JournalNotice binding={binding} />
      {!composers.length && !controls.length && view.loaded && !view.problem && <T tone="muted">{strings.drafts.none}</T>}
      {composers.length > 0 && <SectionLabel>{strings.drafts.composers}</SectionLabel>}
      {composers.map((row) => {
        const id = row.key.slice(5), session = sessions.find((item) => item.sessionId === id), draft = row.draft as ComposerDraft | undefined;
        const unresolved = unresolvedStatus(row.state?.command?.status);
        return (
          <Card key={row.key}>
            <T variant="bodyStrong" lines={1}>{session?.title || id}</T>
            <Note icon={unresolved ? "alert" : "pencil"} tone={unresolved ? "warning" : "muted"}>{unresolved ? strings.drafts.unconfirmedSend : strings.drafts.unsent}</Note>
            {!!draft?.prompt && <T variant="small" tone="text2" lines={3} selectable>{draft.prompt}</T>}
            {!!draft?.photos.length && <Note icon="image">{strings.drafts.pictures(draft.photos.length)}</Note>}
            <View style={{ flexDirection: "row" }}><Button small variant="secondary" icon="chats" label={strings.drafts.openOriginal} onPress={() => open(id)} /></View>
            {!session && unresolved && <CommandStatus formKey={row.key} forms={binding.forms} active={active} />}
          </Card>
        );
      })}
      {controls.length > 0 && <SectionLabel>{strings.drafts.controls}</SectionLabel>}
      {controls.map((row) => <ControlCard key={row.key} binding={binding} row={row} active={active} onOpen={open} onCreate={() => { onClose(); onCreate(); }} />)}
      <Confirm visible={confirm} title={strings.drafts.eraseTitle} body={strings.drafts.eraseBody} confirmLabel={strings.drafts.eraseConfirm} cancelLabel={strings.common.cancel} danger busy={erasing}
        disabled={binding.forms.rows().some((row) => (row.key.startsWith("send:") || isControl(row.key)) && row.state?.pending)}
        onCancel={() => setConfirm(false)} onConfirm={() => {
          setErasing(true); void binding.erase().then(() => setConfirm(false)).catch(() => undefined).finally(() => setErasing(false));
        }} />
    </Sheet>
  );
}

function ControlCard({ binding, row, active, onOpen, onCreate }: { binding: ComposerBinding; row: ReturnType<typeof controlRows>[number]; active: boolean; onOpen(id: string): void; onCreate(): void }) {
  const strings = useStrings();
  const command = row.state?.command, unresolved = unresolvedStatus(command?.status), context = binding.context(row.key);
  const p = command ? JSON.parse(command.checkpoint().encodedParams) : undefined;
  const d = row.draft as Record<string, unknown> | undefined;
  const sessionId = p?.sessionId ?? context?.sessionId;
  const words = p?.prompt ?? p?.response?.feedback ?? p?.response?.clarification ?? (typeof row.draft === "string" ? row.draft : d?.clarification);
  const creation = row.key === "session.create" ? p ?? d : undefined;
  const values = p?.response?.values ?? d?.values;
  const action = p?.response?.action as "accept" | "decline" | "cancel" | undefined;
  return (
    <Card>
      <T variant="bodyStrong">{kindOf(strings, row.key)}</T>
      {!!context?.title && <T variant="small" tone="text2" selectable>{context.title}</T>}
      <Note icon={unresolved ? "alert" : "pencil"} tone={unresolved ? "warning" : "muted"}>{unresolved ? strings.drafts.unconfirmedControl : strings.drafts.unsubmitted}</Note>
      {!!context?.choice && <T variant="small" selectable>{context.choice}</T>}
      {!!words && <T variant="small" tone="text2" lines={3} selectable>{String(words)}</T>}
      {values && Object.keys(values).length > 0 && <T variant="small" tone="text2" lines={3} selectable>
        {Object.values(values as Record<string, unknown>).map((value) => Array.isArray(value) ? value.join(" · ") : String(value)).join("\n")}</T>}
      {action && <Note>{strings.drafts.answer[action]}</Note>}
      {creation && <T variant="small" selectable>{`${String(creation.workspacePath ?? "")} · ${AGENTS[String(creation.agent)] ?? String(creation.agent ?? "")}${creation.model ? ` · ${creation.model}` : ""}`}</T>}
      {p?.configId && <T variant="small" selectable>{`${p.configId === "model" ? strings.config.model : strings.config.effort}: ${p.value}`}</T>}
      <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
        {sessionId && <Button small icon="chats" label={strings.drafts.openOriginal} onPress={() => onOpen(sessionId)} />}
        {creation && <Button small icon="plus" label={strings.drafts.openCreate} onPress={onCreate} />}
        {!unresolved && <Button small variant="text" label={strings.drafts.deleteOne} disabled={row.state?.pending}
          onPress={() => { binding.forms.reset(row.key); void binding.flush().catch(() => undefined); }} />}
      </View>
      <CommandStatus formKey={row.key} forms={binding.forms} active={active} />
    </Card>
  );
}
