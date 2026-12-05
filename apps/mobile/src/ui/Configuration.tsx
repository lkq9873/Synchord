import { useEffect, useRef, useState } from "react";
import { Pressable, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { PhoneCatalog } from "../../../desktop/src/phoneContract";
import type { SessionConfigOption } from "../../../desktop/src/generated/SessionConfigOption";
import { modelsFor, effortsFor, firstAgent, phoneSettings } from "../../../../packages/phone-client/conversationChoices";
import { modelSelectLabel } from "../../../desktop/src/agentTransports";
import { choiceText } from "../../../desktop/src/choiceText";
import type { NewConversationDraft as NewDraft } from "../client/controlRecovery";
import type { ScreenProps } from "./Conversation";
import { AgentAvatar, Icon } from "./icons";
import { Button, Chip, Field, RadioList, Sheet, Spinner, T } from "./kit";
import { BarHeader, CommandStatus, folderName, Note } from "./shell";
import { effortName, useLocale, useStrings } from "./strings";
import { KeyboardSafe } from "./KeyboardSafe";
import { useTheme } from "./theme";

export function NewConversation({ client, forms, active, catalog, onCreated, onBack }: ScreenProps & { catalog: PhoneCatalog; onCreated(sessionId: string): void; onBack(): void }) {
  const strings = useStrings(), locale = useLocale(), { colors, radius } = useTheme(), insets = useSafeAreaInsets();
  const [failed, setFailed] = useState<string>();
  const key = "session.create", initial: NewDraft = { workspacePath: catalog.projects[0]?.workspacePath ?? "", agent: "" }, draft = forms.draft(key, initial);
  // The Agents of the side the chosen project runs on (no side is the default): one that side does not have gives way to its first.
  const folder = draft.workspacePath || undefined;
  useEffect(() => {
    let live = true;
    setFailed(undefined);
    if (active) void client.conversations.loadAgents(folder).then((listed) => {
      if (!live) return;
      const current = forms.draft(key, initial);
      const usable = listed.some((entry) => entry.id === current.agent && entry.available);
      if (!usable && !forms.locked(key)) forms.edit(key, { ...current, agent: firstAgent(listed, catalog)?.id ?? "" });
    }, (cause) => { if (live) setFailed(cause instanceof Error ? cause.message : "Agent discovery failed."); });
    return () => { live = false; };
  }, [client, client.generation, active, folder]);
  const listed = client.conversations.agentCatalog(folder), agent = listed?.find((entry) => entry.id === draft.agent), locked = forms.locked(key);
  const result = forms.state(key)?.result as { sessionId?: string } | undefined;
  useEffect(() => {
    if (result?.sessionId && !forms.state(key)?.pending && forms.state(key)?.command?.status === "completed") { forms.reset(key); onCreated(result.sessionId); }
  }, [result, forms.state(key)?.pending, forms, onCreated]);
  const dangerous = !!draft.permissionMode && !!agent?.dangerousPermissionModes.includes(draft.permissionMode);
  const change = (patch: Partial<NewDraft>) => forms.edit(key, { ...draft, ...patch });
  const ready = active && !!agent?.available && !!draft.workspacePath && (!dangerous || draft.acknowledged === true) && !locked;
  const create = () => { void forms.submit(key, () => client.conversations.prepareCreate({ ...draft, agent: agent!.id })).catch(() => undefined); };
  const available = listed?.filter((entry) => entry.available) ?? [];
  const efforts = agent?.launch.reasoningEffort ? effortsFor(agent, draft.model ?? "") : [];

  return (
    <KeyboardSafe>
      <BarHeader title={strings.create.title} onBack={onBack} backLabel={strings.common.back} />
      <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: 16, gap: 20 }} keyboardShouldPersistTaps="handled">
        <Field label={strings.create.project}>
          {catalog.projects.length
            ? <RadioList label={strings.create.project} disabled={locked} value={draft.workspacePath} onChange={(workspacePath) => change({ workspacePath })}
              options={catalog.projects.map((project) => ({ value: project.workspacePath, label: project.name?.trim() || folderName(project.workspacePath), detail: project.workspacePath }))} />
            : <Note icon="folder">{strings.create.noProjects}</Note>}
        </Field>
        <Field label={strings.create.agent}>
          {!listed && !failed && <View style={{ flexDirection: "row", gap: 8, alignItems: "center" }}><Spinner label={strings.create.loadingAgents} /><T variant="small" tone="muted">{strings.create.loadingAgents}</T></View>}
          {listed && !available.length && <Note icon="info">{strings.create.noAgents}</Note>}
          <View style={{ gap: 8 }}>
            {available.map((entry) => {
              const on = entry.id === draft.agent;
              return (
                <Pressable key={entry.id} accessibilityRole="radio" accessibilityLabel={entry.name} accessibilityState={{ checked: on, disabled: locked }} disabled={locked}
                  onPress={() => change({ agent: entry.id as NewDraft["agent"], model: "", reasoningEffort: "", permissionMode: "", acknowledged: false })}
                  style={{ flexDirection: "row", alignItems: "center", gap: 12, padding: 10, borderRadius: radius.md, borderWidth: 1,
                    borderColor: on ? colors.text : colors.line, backgroundColor: on ? colors.raised : colors.card }}>
                  <AgentAvatar agent={entry.id} size={34} />
                  <T variant="bodyStrong" style={{ flex: 1 }}>{entry.name}</T>
                  {on && <Icon name="check" size={18} strokeWidth={2.4} />}
                </Pressable>
              );
            })}
          </View>
          {!!failed && (
            <View style={{ gap: 8 }}>
              <Note icon="alert" tone="danger">{failed}</Note>
              <View style={{ flexDirection: "row" }}>
                <Button small icon="refresh" label={strings.create.rereadAgents} disabled={!active}
                  onPress={() => { void client.conversations.loadAgents(folder).then(() => setFailed(undefined), (cause) => setFailed(String(cause))); }} />
              </View>
            </View>
          )}
        </Field>
        {!!agent?.launch.model && (
          <Field label={strings.create.model}>
            <RadioList label={strings.create.model} disabled={locked} value={draft.model ?? ""} onChange={(model) => change({ model, reasoningEffort: "" })}
              options={[{ value: "", label: strings.common.agentDefault },
                ...modelsFor(agent, draft.model).map((choice) => ({ value: choice.value, label: modelSelectLabel(choice), detail: choice.description && choiceText(locale, choice.description) }))]} />
          </Field>
        )}
        {efforts.length > 0 && (
          <Field label={strings.create.effort}>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
              {[{ value: "", label: strings.common.agentDefault }, ...efforts.map((value) => ({ value, label: effortName(strings, value) }))].map((option) => (
                <Chip key={option.value || "default"} label={option.label} selected={(draft.reasoningEffort ?? "") === option.value}
                  onPress={locked ? undefined : () => change({ reasoningEffort: option.value })} />
              ))}
            </View>
          </Field>
        )}
        {!!agent?.permissionModes.length && (
          <Field label={strings.create.mode}>
            <RadioList label={strings.create.mode} disabled={locked} value={draft.permissionMode ?? ""} onChange={(permissionMode) => change({ permissionMode, acknowledged: false })}
              options={[{ value: "", label: strings.common.agentDefault }, ...agent.permissionModes.map((mode) => ({ value: mode.value, label: choiceText(locale, mode.name) }))]} />
          </Field>
        )}
        {dangerous && (
          <Pressable accessibilityRole="checkbox" accessibilityLabel={strings.create.acknowledge} accessibilityState={{ checked: draft.acknowledged === true, disabled: locked }}
            disabled={locked} onPress={() => change({ acknowledged: !draft.acknowledged })}
            style={{ flexDirection: "row", gap: 12, alignItems: "flex-start", padding: 12, borderRadius: radius.md, backgroundColor: colors.warningSoft, borderWidth: 1, borderColor: colors.warningLine }}>
            <View style={{ width: 20, height: 20, borderRadius: 5, borderWidth: 2, borderColor: colors.warningText, backgroundColor: draft.acknowledged ? colors.warningText : "transparent",
              alignItems: "center", justifyContent: "center", marginTop: 1 }}>{draft.acknowledged && <Icon name="check" size={13} color={colors.bg} strokeWidth={3} />}</View>
            <T variant="small" tone="warning" style={{ flex: 1 }}>{strings.create.acknowledge}</T>
          </Pressable>
        )}
        <CommandStatus formKey={key} forms={forms} active={active} />
      </ScrollView>
      <View style={{ paddingHorizontal: 16, paddingTop: 10, paddingBottom: Math.max(insets.bottom, 12), borderTopWidth: 1, borderTopColor: colors.line }}>
        <Button variant="primary" icon="plus" label={strings.create.create} disabled={!ready} onPress={create} />
      </View>
    </KeyboardSafe>
  );
}

/** The conversation's model and effort, changed between turns. */
export function ConversationSettings({ client, forms, active, sessionId, visible, onClose }: ScreenProps & { sessionId: string; visible: boolean; onClose(): void }) {
  const strings = useStrings();
  const [error, setError] = useState<string>();
  useEffect(() => {
    if (!visible) return;
    let current = true, watched = -1;
    setError(undefined);
    const watch = () => { if (client.open && watched !== client.generation) { watched = client.generation; void client.watch([sessionId]).catch(() => { watched = -1; }); } };
    const unsubscribe = client.subscribe(watch); watch();
    if (active) void client.conversations.loadSettings(sessionId).catch((cause) => { if (current) setError(cause instanceof Error ? cause.message : "Settings unavailable."); });
    return () => { current = false; unsubscribe(); if (client.open) void client.unwatch([sessionId]).catch(() => undefined); };
  }, [client, client.generation, active, sessionId, visible]);
  const settings = phoneSettings(client.conversations.settings(sessionId) ?? []);
  const session = client.snapshot().state?.catalog?.sessions.find((entry) => entry.sessionId === sessionId);
  const idle = session?.runtime === "ready" && !session.activeTurnId;
  return (
    <Sheet visible={visible} title={strings.config.title} onClose={onClose} closeLabel={strings.common.close}>
      {!idle && <Note icon="clock">{strings.config.whileRunning}</Note>}
      {settings.map((option) => <Setting key={option.id} {...{ client, forms, active, sessionId, option, idle }} />)}
      {!settings.length && !error && <Note icon="info">{strings.config.none}</Note>}
      {!!error && <Note icon="alert" tone="danger">{error}</Note>}
    </Sheet>
  );
}

function Setting({ client, forms, active, sessionId, option, idle }: ScreenProps & { sessionId: string; option: SessionConfigOption; idle: boolean }) {
  const strings = useStrings(), locale = useLocale(), key = `config:${sessionId}:${option.id}`, entry = forms.state(key), last = useRef<unknown>(undefined);
  const [error, setError] = useState<string>();
  useEffect(() => {
    if (entry?.command?.status !== "completed" || !entry.result || last.current === entry.command) return;
    last.current = entry.command;
    if (active) void client.conversations.loadSettings(sessionId).catch((cause) => setError(String(cause)));
  }, [client, sessionId, entry?.result, entry?.command, active]);
  const items = option.choices.map((choice) => ({ value: choice.value, label: option.id === "model" ? modelSelectLabel(choice) : choiceText(locale, choice.name), detail: choice.description ? choiceText(locale, choice.description) : undefined }));
  if (!items.some((item) => item.value === String(option.currentValue))) items.unshift({ value: String(option.currentValue), label: String(option.currentValue), detail: strings.config.savedValue });
  return (
    <Field label={option.id === "model" ? strings.config.model : strings.config.effort} hint={option.changeBehavior !== "live" ? strings.config.newConversationOnly : undefined}>
      <RadioList label={option.id === "model" ? strings.config.model : strings.config.effort} value={String(option.currentValue)}
        disabled={!active || !idle || forms.locked(key) || option.changeBehavior !== "live"} options={items}
        onChange={(value) => {
          if (value === option.currentValue) return;
          forms.reset(key);
          void forms.submit(key, () => client.conversations.prepareConfigure(sessionId, option.id as "model" | "reasoning_effort", value)).catch(() => undefined);
        }} />
      {!!error && <Note icon="alert" tone="danger">{error}</Note>}
      <CommandStatus formKey={key} forms={forms} active={active} />
    </Field>
  );
}
