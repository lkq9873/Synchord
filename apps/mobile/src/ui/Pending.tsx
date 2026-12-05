import { useEffect, useState } from "react";
import { Linking, Pressable, ScrollView, View } from "react-native";
import type { PhonePending, PhoneSessionSummary } from "../../../desktop/src/phoneContract";
import type { ApprovalDetail } from "../../../desktop/src/generated/ApprovalDetail";
import type { ApprovalOption } from "../../../desktop/src/generated/ApprovalOption";
import type { UserInputResponse } from "../../../desktop/src/generated/UserInputResponse";
import type { InputField } from "../../../desktop/src/generated/InputField";
import { CHAT_ABOUT_THIS, inputValid, planInterview, setInputValue } from "../../../desktop/src/inputValues";
import { agentApprovalTitle, approvalOptionLabel } from "../../../desktop/src/agentdText";
import type { ScreenProps } from "./Conversation";
import { AgentAvatar, Icon } from "./icons";
import { Actions, Button, Card, Empty, Field, Input, RadioList, Spinner, Switch, T } from "./kit";
import type { RecordedScope } from "./RecordedMedia";
import { CommandStatus, folderName, LargeHeader, Note } from "./shell";
import { AGENTS, useLocale, useStrings, useText } from "./strings";
import { ToolDetails } from "./ToolDetails";
import { useTheme } from "./theme";
import { whenWords } from "./time";

function Evidence({ detail, scope }: { detail?: ApprovalDetail; scope: RecordedScope }) {
  const strings = useStrings(), text = useText().approval;
  if (!detail || (!detail.tool && !detail.reason && !detail.plan && !detail.escalations?.length && !detail.omittedEscalations)) {
    return <Note icon="info">{text.noDetail("Agent")}</Note>;
  }
  return (
    <View style={{ gap: 8 }}>
      {!!detail.reason && <T tone="text2" selectable>{detail.reason}</T>}
      {!!detail.plan && <T tone="text2" selectable>{detail.plan}</T>}
      {detail.tool && <ToolDetails detail={detail.tool} scope={scope} />}
      {detail.escalations?.map((grant, index) => (
        <Note key={index} icon={grant.type === "network" ? "globe" : grant.type === "terminal_input" ? "terminal" : "folder"}>
          {grant.type === "network" ? `${strings.pending.network} · ${grant.host ?? "?"} ${grant.protocol ?? ""}`.trim()
            : grant.type === "terminal_input" ? strings.pending.terminalInput
              : `${grant.type === "write_root" || grant.write ? strings.pending.write : strings.pending.read} · ${grant.path}`}
        </Note>
      ))}
      {!!detail.omittedEscalations && <Note>{strings.pending.omittedAccess(detail.omittedEscalations)}</Note>}
    </View>
  );
}

/** Which conversation is asking, and when. Tapping it opens the conversation. */
function Asker({ session, agent, at, onOpen }: { session?: PhoneSessionSummary; agent?: string; at?: number; onOpen(): void }) {
  const strings = useStrings(), locale = useLocale(), { colors } = useTheme();
  const meta = [AGENTS[session?.agent ?? agent ?? ""] ?? "Agent", session ? session.projectName ?? folderName(session.workspacePath) : "", at ? whenWords(locale, at) : ""].filter(Boolean).join(" · ");
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={strings.common.openConversation} onPress={onOpen} style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
      <AgentAvatar agent={session?.agent ?? agent ?? ""} size={34} />
      <View style={{ flex: 1, minWidth: 0 }}>
        <T variant="bodyStrong" lines={1}>{session?.title || strings.common.untitled}</T>
        <T variant="caption" tone="muted" lines={1}>{meta}</T>
      </View>
      <Icon name="chevronRight" size={18} color={colors.muted} />
    </Pressable>
  );
}

type Tone = "negative" | "persistent" | "positive";
function toneOf(option: ApprovalOption): Tone {
  const words = `${option.optionId} ${option.label}`.toLowerCase();
  if (/deny|denied|reject|decline|abort|cancel|\bno\b|don't|do not|拒绝|拒否/.test(words)) return "negative";
  if (/always|session|forever|remember|all |总是|始终|常に|セッション/.test(words)) return "persistent";
  return "positive";
}

function ApprovalCard({ client, forms, active, item, onOpen, focused }: ScreenProps & { item: Extract<PhonePending, { kind: "approval" }>; onOpen(sessionId: string): void; focused: boolean }) {
  const locale = useLocale(), text = useText(), strings = useStrings(), key = `approval:${item.requestId}`;
  const session = client.snapshot().state?.catalog?.sessions.find((entry) => entry.sessionId === item.request.sessionId);
  const answered = forms.state(key)?.command?.status === "completed";
  const locked = forms.locked(key) || answered, feedback = forms.draft(key, "");
  const feedbackOption = item.request.detail?.feedbackOption;
  const answer = (option: ApprovalOption) => {
    void forms.submit(key, () => client.actions.prepareApproval(item.requestId, { optionId: option.optionId,
      ...(feedbackOption === option.optionId ? { feedback: feedback.trim() } : {}) })).catch(() => undefined);
  };
  const disabled = (option: ApprovalOption) => !active || locked || (feedbackOption === option.optionId && !feedback.trim());
  const options = item.request.options, tones = options.map(toneOf);
  const primary = options.find((_, index) => tones[index] === "positive");
  const negative = options.find((_, index) => tones[index] === "negative");
  const paired = [negative, primary].filter((option): option is ApprovalOption => !!option);
  const rest = options.filter((option) => !paired.includes(option));
  const button = (option: ApprovalOption, variant: "primary" | "secondary" | "ghost", grow = false) =>
    <Button key={option.optionId} grow={grow} variant={variant} label={approvalOptionLabel(locale, option.label)} disabled={disabled(option)} onPress={() => answer(option)} />;
  return (
    <Card tone={focused ? "focus" : "plain"}>
      {focused && <Note icon="bell">{strings.pending.fromNotification}</Note>}
      <Asker session={session} onOpen={() => onOpen(item.request.sessionId)} />
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Icon name="shield" size={18} />
        <T variant="bodyStrong" style={{ flex: 1 }} selectable>{agentApprovalTitle(locale, item.request.title)}</T>
      </View>
      {item.request.detail?.subagent && <Note icon="bot">{text.approval.subagent(item.request.detail.subagent)}</Note>}
      <Evidence detail={item.request.detail} scope={{ client, sessionId: item.request.sessionId, active }} />
      {feedbackOption && (
        <Input accessibilityLabel={text.approval.feedback} placeholder={text.approval.feedback} value={feedback} multiline editable={!locked}
          onChangeText={(value) => forms.edit(key, value)} />
      )}
      {paired.length > 0 && <Actions>{paired.map((option) => button(option, option === primary ? "primary" : "secondary", true))}</Actions>}
      {rest.map((option) => button(option, tones[options.indexOf(option)] === "persistent" ? "ghost" : "secondary"))}
      {answered && <Note icon="check">{strings.pending.answered}</Note>}
      <CommandStatus formKey={key} forms={forms} active={active} />
    </Card>
  );
}

function QuestionField({ field, values, disabled, onChange }: { field: InputField; values: UserInputResponse["values"]; disabled: boolean; onChange(value: UserInputResponse["values"][string] | undefined): void }) {
  const strings = useStrings(), words = useText().userInput, { colors, radius, font } = useTheme(), value = values[field.id];
  const [number, setNumber] = useState(value === undefined ? "" : String(value));
  useEffect(() => { if (!Object.is(value, number === "" ? undefined : Number(number))) setNumber(value === undefined ? "" : String(value)); }, [value]);
  const label = `${field.label}${field.required ? " *" : ""}`;
  // A choice's preview (Grok Build's snippets): the chosen one's, beneath the choices, never in a label or the answer.
  const preview = field.kind === "single_select" ? field.choices.find((choice) => choice.value === value)?.preview : undefined;
  if (field.kind === "single_select") return (
    <Field label={label} hint={field.description || undefined}>
      <RadioList label={field.label} disabled={disabled} value={typeof value === "string" ? value : undefined} onChange={onChange}
        options={field.choices.map((choice) => ({ value: choice.value, label: choice.label, detail: choice.description ?? undefined }))} />
      {preview && <View accessibilityLabel={words.preview} style={{ marginTop: 8, padding: 10, borderRadius: radius.md, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.raised }}>
        <T variant="small" selectable style={{ fontFamily: font.mono }}>{preview}</T>
      </View>}
    </Field>
  );
  if (field.kind === "multi_select") return (
    <Field label={label} hint={field.description || undefined}>
      <View style={{ gap: 8 }}>
        {field.choices.map((choice) => {
          const chosen = Array.isArray(value) && value.includes(choice.value);
          return (
            <Pressable key={choice.value} accessibilityRole="checkbox" accessibilityLabel={choice.label} accessibilityState={{ checked: chosen, disabled }} disabled={disabled}
              onPress={() => { const previous = Array.isArray(value) ? value as string[] : [], next = chosen ? previous.filter((entry) => entry !== choice.value) : [...previous, choice.value]; onChange(next.length ? next : undefined); }}
              style={{ flexDirection: "row", alignItems: "center", gap: 12, paddingVertical: 11, paddingHorizontal: 12, borderRadius: radius.md, borderWidth: 1,
                borderColor: chosen ? colors.text : colors.line, backgroundColor: chosen ? colors.raised : colors.card, opacity: disabled ? 0.5 : 1 }}>
              <View style={{ width: 18, height: 18, borderRadius: 5, borderWidth: 2, borderColor: chosen ? colors.text : colors.muted, backgroundColor: chosen ? colors.text : "transparent",
                alignItems: "center", justifyContent: "center" }}>{chosen && <Icon name="check" size={12} color={colors.bg} strokeWidth={3} />}</View>
              <View style={{ flex: 1 }}><T>{choice.label}</T>{!!choice.description && <T variant="small" tone="muted">{choice.description}</T>}</View>
            </Pressable>
          );
        })}
      </View>
    </Field>
  );
  if (field.kind === "boolean") return (
    <Field label={label} hint={field.description || undefined}>
      <RadioList label={field.label} disabled={disabled} value={value === undefined ? "" : String(value) as "" | "true" | "false"}
        onChange={(chosen) => onChange(chosen === "" ? undefined : chosen === "true")}
        options={[{ value: "true" as const, label: strings.common.yes }, { value: "false" as const, label: strings.common.no }, { value: "" as const, label: strings.common.unset }]} />
    </Field>
  );
  return (
    <Field label={label} hint={field.description || undefined}>
      <Input accessibilityLabel={field.label} value={field.kind === "text" ? value === undefined ? "" : String(value) : number} editable={!disabled}
        multiline={field.kind === "text"} keyboardType={field.kind === "text" ? "default" : "numeric"}
        onChangeText={(word) => { if (field.kind !== "text") setNumber(word); onChange(!word ? undefined : field.kind === "text" ? Array.from(word).slice(0, field.maxLength ?? 4096).join("") : Number(word)); }} />
    </Field>
  );
}

function QuestionCard({ client, forms, active, item, onOpen, focused }: ScreenProps & { item: Extract<PhonePending, { kind: "input" }>; onOpen(sessionId: string): void; focused: boolean }) {
  const text = useText().userInput, strings = useStrings(), key = `input:${item.requestId}`;
  const [pageError, setPageError] = useState<string>();
  const session = client.snapshot().state?.catalog?.sessions.find((entry) => entry.sessionId === item.request.sessionId);
  const draft = forms.draft<{ values: UserInputResponse["values"]; clarification: string }>(key, { values: {}, clarification: "" });
  const answered = forms.state(key)?.command?.status === "completed";
  const locked = forms.locked(key) || answered;
  const valid = inputValid(item.request.fields, draft.values) && (!item.request.fields.length || Object.keys(draft.values).length > 0);
  const answer = (action: UserInputResponse["action"]) => {
    void forms.submit(key, () => client.actions.prepareInput(item.requestId, { action,
      values: action === "accept" && !draft.clarification.trim() ? draft.values : {},
      ...(action === "accept" && draft.clarification.trim() ? { clarification: draft.clarification.trim() } : {}) })).catch(() => undefined);
  };
  const page = (() => { try { const url = new URL(item.request.url ?? ""); return url.protocol === "https:" || url.protocol === "http:" ? url : undefined; } catch { return undefined; } })();
  // Grok Build's plan mode: its own two ways out, and no reply in words (it would never reach Grok).
  const interview = planInterview(session?.agent, item.request);
  return (
    <Card tone={focused ? "focus" : "plain"}>
      {focused && <Note icon="bell">{strings.pending.fromNotification}</Note>}
      <Asker session={session} onOpen={() => onOpen(item.request.sessionId)} />
      <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
        <View style={{ paddingTop: 2 }}><Icon name="help" size={18} /></View>
        <T variant="bodyStrong" style={{ flex: 1 }} selectable>{item.request.title}</T>
      </View>
      {item.request.subagent && <Note icon="bot">{text.askedBySubagent(item.request.subagent)}</Note>}
      {item.request.askedBy && <Note>{text.askedBy(item.request.askedBy)}</Note>}
      {item.request.url ? (
        <View style={{ gap: 8 }}>
          <T variant="small" tone="text2" selectable>{item.request.url}</T>
          <View style={{ flexDirection: "row" }}>
            <Button small icon="external" label={text.open} disabled={!page || locked}
              onPress={() => { setPageError(undefined); void Linking.openURL(page!.href).catch(() => setPageError(strings.pending.openLinkFailed)); }} />
          </View>
          {!!pageError && <Note icon="alert" tone="danger">{pageError}</Note>}
        </View>
      ) : (
        <View style={{ gap: 14 }}>
          {item.request.fields.map((field) => <QuestionField key={field.id} field={field} values={draft.values} disabled={locked}
            onChange={(value) => forms.edit(key, { ...draft, clarification: "", values: setInputValue(item.request.fields, draft.values, field.id, value) })} />)}
          {item.request.clarifies && !interview && (
            <Field label={text.explainField}>
              <Input accessibilityLabel={text.explainField} value={draft.clarification} editable={!locked} multiline
                onChangeText={(clarification) => forms.edit(key, { values: {}, clarification: Array.from(clarification).slice(0, 500).join("") })} />
            </Field>
          )}
        </View>
      )}
      <Actions>
        <Button grow label={interview ? text.skipInterview : text.skip} disabled={!active || locked} onPress={() => answer("decline")} />
        <Button grow variant="primary" label={item.request.url ? text.done : text.submit} disabled={!active || locked || (!item.request.url && !valid && !draft.clarification.trim())} onPress={() => answer("accept")} />
      </Actions>
      {interview && <Button label={text.chatAboutThis} disabled={!active || locked}
        onPress={() => { void forms.submit(key, () => client.actions.prepareInput(item.requestId, CHAT_ABOUT_THIS)).catch(() => undefined); }} />}
      {interview && <Note>{text.chatAboutThisHint}</Note>}
      <Button variant="text" label={text.cancel} disabled={!active || locked} onPress={() => answer("cancel")} />
      {answered && <Note icon="check">{strings.pending.answered}</Note>}
      <CommandStatus formKey={key} forms={forms} active={active} />
    </Card>
  );
}

export function PendingCard(props: ScreenProps & { item: PhonePending; onOpen(sessionId: string): void; focused?: boolean }) {
  return props.item.kind === "input"
    ? <QuestionCard {...props} item={props.item} focused={!!props.focused} />
    : <ApprovalCard {...props} item={props.item} focused={!!props.focused} />;
}

export function PendingScreen({ requests, focusedRequest, ready, connected, onOpen, ...common }: ScreenProps & {
  requests: PhonePending[]; focusedRequest?: string; ready: boolean; connected: boolean; onOpen(sessionId: string): void;
}) {
  const strings = useStrings();
  const sorted = [...requests].sort((a, b) => Number(b.requestId === focusedRequest) - Number(a.requestId === focusedRequest));
  return (
    <ScrollView key={focusedRequest ?? "pending"} contentContainerStyle={{ paddingBottom: 24 }} keyboardShouldPersistTaps="handled">
      <LargeHeader title={strings.pending.title} subtitle={requests.length ? <T variant="small" tone="muted">{strings.pending.count(requests.length)}</T> : undefined} />
      <View style={{ paddingHorizontal: 14, gap: 12 }}>
        {!ready && <View style={{ flexDirection: "row", gap: 8, alignItems: "center", paddingHorizontal: 6 }}><Spinner label={strings.pending.checking} /><T variant="small" tone="muted">{strings.pending.checking}</T></View>}
        {sorted.map((item) => <PendingCard key={item.requestId} {...common} item={item} onOpen={onOpen} focused={item.requestId === focusedRequest} />)}
        {ready && connected && !requests.length && <Empty icon="inbox" title={strings.pending.empty} body={strings.pending.emptyBody} />}
      </View>
    </ScrollView>
  );
}
