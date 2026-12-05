import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ActivityIndicator, FlatList, Keyboard, Pressable, Text, TextInput, View } from "react-native";
import { KeyboardSafe } from "./KeyboardSafe";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import type { PhoneForms } from "../../../../packages/phone-client/forms";
import { PHONE_IMAGE_LIMITS, type PhoneSessionSummary } from "../../../desktop/src/phoneContract";
import { conversationTurnsFromEvents, projectRenderedTurns, type RenderedTurn } from "../../../desktop/src/sessionHydration";
import { SessionFeed, type FeedState } from "../../../desktop/src/phone/feed";
import { latestContextUsage, type ContextReading } from "../../../desktop/src/contextUsage";
import { modelSelectLabel } from "../../../desktop/src/agentTransports";
import { choiceText } from "../../../desktop/src/choiceText";
import type { ComposerDraft } from "../client/photos";
import { usePickerRecovery, usePickerView } from "../client/usePickerRecovery";
import { AgentWorkingMark } from "./AgentWorkingMark";
import { Icon } from "./icons";
import { Empty, Spinner, T } from "./kit";
import { PhotoStrip, usePhotoPicker } from "./PhotoAttachments";
import { RecoveryProblemText } from "./PickerRecovery";
import { SubagentsSheet } from "./Subagents";
import { Chip, StartChoiceChips, useLaunchOptions } from "./StartChoices";
import { CommandStatus, Note } from "./shell";
import { AGENTS, effortName, useLocale, useStrings, useText } from "./strings";
import { ServiceWarnings } from "./ServiceWarnings";
import { RewoundTurns, Turn } from "./Thread";
import { WorkspacePath } from "./workspacePath";
import { type, useTheme } from "./theme";

export type ScreenProps = { client: PhoneConnection; forms: PhoneForms; active: boolean };
const empty: ComposerDraft = { prompt: "", photos: [] };

/** The current model and effort as words, from the conversation's own settings. */
function settingsWords(feed: FeedState, sessionId: string, efforts: (value: string) => string, said: (name: string) => string): string | undefined {
  const options = feed.view?.session.sessionId === sessionId ? feed.view.snapshot.configOptions : undefined;
  if (!options) return undefined;
  const words = ["model", "reasoning_effort"].flatMap((id) => {
    const option = options.find((entry) => entry.id === id);
    if (!option || option.currentValue === "") return [];
    const choice = option.choices.find((entry) => entry.value === String(option.currentValue));
    return [id === "model" ? (choice ? modelSelectLabel(choice) : String(option.currentValue)) : choice ? said(choice.name) : efforts(String(option.currentValue))];
  });
  return words.length ? words.join(" · ") : undefined;
}

/** With the keyboard up, the gesture bar's inset is under the keyboard. */
function useKeyboardShown(): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const show = Keyboard.addListener("keyboardDidShow", () => setShown(true)), hide = Keyboard.addListener("keyboardDidHide", () => setShown(false));
    return () => { show.remove(); hide.remove(); };
  }, []);
  return shown;
}

export function Conversation({ client, forms, active, session, onSettings, notices, onReading }: ScreenProps & { session: PhoneSessionSummary; onSettings?(): void; notices?: ReactNode;
  /** The context window's fill as the conversation reports it, for the head's ring. */
  onReading?(reading: ContextReading | undefined): void }) {
  const strings = useStrings(), locale = useLocale(), text = useText().phone.session, { colors, radius } = useTheme(), insets = useSafeAreaInsets(), keyboard = useKeyboardShown();
  const uiWords = useText(), subagentsTitle = uiWords.subagents.title;
  const [history, setHistory] = useState<FeedState>({ loading: true, events: [] });
  useEffect(() => {
    const feed = new SessionFeed(client, session.sessionId, setHistory);
    const events = client.subscribeEvents((event) => feed.receive(event));
    const changes = client.subscribe(() => { if (client.open) void feed.sync(); else feed.disconnected(); });
    void feed.sync(); return () => { events(); changes(); feed.stop(); };
  }, [client, session.sessionId]);
  const turns = useMemo(() => projectRenderedTurns(conversationTurnsFromEvents(history.events), history.events), [history.events]);
  const context = useMemo(() => latestContextUsage(history.view?.session.sessionId === session.sessionId ? history.view.snapshot.contextUsage : undefined, history.events), [history.view, history.events, session.sessionId]);
  useEffect(() => { onReading?.(context); }, [context?.used, context?.size]); // eslint-disable-line react-hooks/exhaustive-deps
  // Drawn from its newest end: a conversation opens on its latest words with
  // nothing to scroll past (a long one opened at its
  // beginning), and what arrives stays in view while the person is there.
  // Rewound turns, run by run, fold under one line where they were (the desktop's `RewoundTurns`).
  const newestFirst = useMemo(() => {
    const items: Array<{ key: string; turns: RenderedTurn[]; rewound: boolean }> = [];
    for (const turn of turns) {
      const last = items.at(-1);
      if (turn.rewound && last?.rewound) last.turns.push(turn);
      else items.push({ key: turn.rewound ? `rewound:${turn.turnId}` : turn.turnId, turns: [turn], rewound: !!turn.rewound });
    }
    return items.reverse();
  }, [turns]), fromEnd = newestFirst.length > 0;
  const key = `send:${session.sessionId}`, stopKey = `cancel:${session.sessionId}:${session.activeTurnId ?? ""}`;
  const [picking, setPicking] = useState(false), pickingNow = useRef(false);
  const recovery = usePickerRecovery(), recoveryView = usePickerView();
  const recovering = !!recoveryView?.busy || recovery?.blocks(session.sessionId) === true;
  useEffect(() => { pickingNow.current = false; setPicking(false); }, [key]);
  const draft = forms.draft<ComposerDraft>(key, empty), { prompt, photos } = draft, locked = forms.locked(key), entry = forms.state(key);
  const running = !!session.activeTurnId;
  const imagesAllowed = history.view?.session.sessionId === session.sessionId && history.view.snapshot.acceptsImagePrompts === true;
  const enabled = active && !locked && !picking && !recovering && (running ? photos.length === 0 && !!prompt.trim() && session.actions.steer.available
    : (!!prompt.trim() || photos.length > 0) && (photos.length === 0 || imagesAllowed) && session.actions.start.available);
  const scope = { client, sessionId: session.sessionId, active };
  const photosPicker = usePhotoPicker({ forms, formKey: key, allowed: imagesAllowed, active, onPicking: (value) => { pickingNow.current = value; setPicking(value); } });
  useEffect(() => {
    if (entry?.result && !entry.pending && entry.command?.status === "completed" && (!("accepted" in (entry.result as object)) || (entry.result as { accepted: boolean }).accepted)) forms.reset(key);
  }, [entry?.result, entry?.pending, entry?.command?.status, forms, key]);
  const send = () => {
    if (!enabled || pickingNow.current || recovery?.snapshot().busy || recovery?.blocks(session.sessionId)) return;
    void forms.submit<unknown>(key, () => running
      ? client.actions.prepareSteer(session.sessionId, session.activeTurnId!, prompt)
      : client.actions.prepareStart(session.sessionId, prompt, photos.map((photo) => photo.attachment))).catch(() => undefined);
  };
  const stop = () => { void forms.submit(stopKey, () => client.actions.prepareCancel(session.sessionId, session.activeTurnId!)).catch(() => undefined); };
  const settings = settingsWords(history, session.sessionId, (value) => effortName(strings, value), (name) => choiceText(locale, name));
  const notAccepted = (entry?.result as { accepted?: boolean } | undefined)?.accepted === false;
  const readsWholeOutput = !!session.live && session.agent === "muse" && session.transport === "msp";
  const photoBlocked = !active || !imagesAllowed || locked || picking || photosPicker.blocked || photos.length >= PHONE_IMAGE_LIMITS.count;
  const stopDisabled = !active || !session.actions.cancel.available || forms.locked(stopKey);
  // The desktop's Subagents tab, where the Agent has one. Codex reads its
  // children from its running app-server; the others keep them with the record.
  const [subagentsOpen, setSubagentsOpen] = useState(false);
  const hasSubagents = history.view?.session.sessionId === session.sessionId && history.view.snapshot.commands?.some((command) => command.action.type === "show_subagents") === true
    && (session.live || session.agent !== "codex");
  // What it was started with and keeps: its appended prompt and its tool limits (the desktop's, beside its title).
  const launchOptions = useLaunchOptions(client, session.sessionId, active);
  const startChoices = !!launchOptions?.appendSystemPrompt?.trim() || Object.keys(launchOptions?.toolRestrictions ?? {}).length > 0;

  const reading = history.loading || history.error ? (
    <View style={{ gap: 8, alignItems: "center" }}>
      {history.loading && <Spinner label={strings.chat.loading} />}
      {!!history.error && <Note icon="alert" tone="danger">{history.error}</Note>}
    </View>) : null;
  // A turn waiting on the Agent's scheduled retry says so itself, as on the desktop: no working line under it.
  const retrying = running && turns.some((turn) => turn.turnId === session.activeTurnId && !!turn.retry);
  const working = running && !retrying ? (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
      <AgentWorkingMark agent={session.agent} />
      <T variant="small" tone="muted">{strings.chat.working}</T>
    </View>) : null;

  return (
    <KeyboardSafe>
      <WorkspacePath.Provider value={session.workspacePath}>
      <FlatList data={newestFirst} inverted={fromEnd} keyExtractor={(item) => item.key} style={{ flex: 1 }}
        contentContainerStyle={{ padding: 16, gap: 22, flexGrow: 1, ...(fromEnd ? { justifyContent: "flex-end" as const } : null) }} keyboardShouldPersistTaps="handled"
        // Reading further up is not moved by what arrives below; at the newest end it is followed.
        maintainVisibleContentPosition={fromEnd ? { minIndexForVisible: 0, autoscrollToTopThreshold: 120 } : undefined}
        ListEmptyComponent={!history.loading ? <Empty icon="chats" title={strings.chat.empty} body={strings.chat.emptyBody} /> : null}
        // An inverted list's header is at the bottom of the screen and its footer at the top.
        ListHeaderComponent={fromEnd ? working : reading} ListFooterComponent={fromEnd ? reading : working}
        renderItem={({ item }) => item.rewound ? <RewoundTurns turns={item.turns} scope={scope} readsWholeOutput={readsWholeOutput} />
          : <Turn turn={item.turns[0]} scope={scope} readsWholeOutput={readsWholeOutput} running={item.turns[0].turnId === session.activeTurnId} />} />
      </WorkspacePath.Provider>

      <View style={{ paddingHorizontal: 12, paddingTop: 6, paddingBottom: keyboard ? 8 : Math.max(insets.bottom, 8), gap: 8, backgroundColor: colors.bg }}>
        {notices}
        <ServiceWarnings events={history.events} />
        {!active && <Note icon="wifiOff">{strings.connection.actionsWait}</Note>}
        {photos.length > 0 && running && <Note icon="info">{text.photosAfterTurn}</Note>}
        {photos.length > 0 && !running && !imagesAllowed && <Note icon="info">{strings.chat.checkingImages}</Note>}
        {/* This version of the Agent takes pictures only as attached files
            (Grok Build 1.0.62; the session's imageInputSupported). */}
        {photos.length > 0 && imagesAllowed && history.view?.snapshot.imageInputSupported === false && <Note icon="info">{uiWords.workbench.pictureAsFileHelp}</Note>}
        {!!photosPicker.error && <Note icon="alert" tone="danger">{photosPicker.error}</Note>}
        <RecoveryProblemText problem={photosPicker.recoveryProblem} />
        <CommandStatus formKey={key} forms={forms} active={active} />
        {notAccepted && <Note icon="alert" tone="danger">{strings.chat.notAccepted}</Note>}
        <CommandStatus formKey={stopKey} forms={forms} active={active} />

        {((!!onSettings && session.live) || hasSubagents || startChoices) && (
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 6 }}>
            {!!onSettings && session.live && <Pressable accessibilityRole="button" accessibilityLabel={strings.chat.settings} disabled={!active} onPress={onSettings}
              style={{ flexDirection: "row", alignItems: "center", gap: 4, paddingHorizontal: 10, paddingVertical: 5, borderRadius: 999,
                backgroundColor: colors.chip, borderWidth: 1, borderColor: colors.chipLine, opacity: active ? 1 : 0.5, maxWidth: "100%" }}>
              <Icon name="tune" size={13} color={colors.text2} />
              <Text numberOfLines={1} style={[type.caption, { color: colors.text2, flexShrink: 1 }]}>{settings ?? strings.chat.settings}</Text>
              <Icon name="chevronDown" size={13} color={colors.text2} />
            </Pressable>}
            {hasSubagents && <Chip icon="bot" label={subagentsTitle} onPress={() => setSubagentsOpen(true)} />}
            <StartChoiceChips agent={session.agent} options={launchOptions} />
          </View>
        )}

        <PhotoStrip forms={forms} formKey={key} draft={draft} disabled={locked || picking || !!recoveryView?.busy || recovery?.blocks(session.sessionId) === true} />
        <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 6, padding: 5, borderRadius: radius.lg + 8, backgroundColor: colors.input,
          borderWidth: 1, borderColor: colors.inputLine }}>
          <Pressable accessibilityRole="button" accessibilityLabel={picking ? strings.chat.picking : text.photos} accessibilityState={{ disabled: photoBlocked, busy: picking }}
            disabled={photoBlocked} onPress={() => { void photosPicker.choose(); }}
            style={{ width: 38, height: 38, borderRadius: 19, alignItems: "center", justifyContent: "center", opacity: photoBlocked ? 0.35 : 1 }}>
            {picking ? <ActivityIndicator size="small" color={colors.muted} /> : <Icon name="plus" size={22} color={colors.text2} strokeWidth={2} />}
          </Pressable>
          <TextInput accessibilityLabel={strings.chat.message} value={prompt} multiline editable={!locked && !recovering}
            placeholder={strings.chat.placeholder(AGENTS[session.agent] ?? session.agent)} placeholderTextColor={colors.muted}
            onChangeText={(value) => { if (!forms.locked(key) && !recovery?.snapshot().busy && !recovery?.blocks(session.sessionId)) forms.edit(key, { ...forms.draft<ComposerDraft>(key, empty), prompt: value }); }}
            style={{ flex: 1, minHeight: 38, maxHeight: 140, paddingHorizontal: 4, paddingTop: 9, paddingBottom: 9, fontSize: 16, lineHeight: 21, color: colors.text, textAlignVertical: "top" }} />
          {running && (
            <Pressable accessibilityRole="button" accessibilityLabel={strings.chat.stop} accessibilityState={{ disabled: stopDisabled }} disabled={stopDisabled} onPress={stop}
              style={{ width: 38, height: 38, borderRadius: 19, alignItems: "center", justifyContent: "center", backgroundColor: colors.raised, opacity: stopDisabled ? 0.4 : 1 }}>
              <Icon name="stop" size={18} color={colors.text} />
            </Pressable>
          )}
          <Pressable accessibilityRole="button" accessibilityLabel={running ? uiWords.workbench.steer : strings.chat.send} accessibilityState={{ disabled: !enabled }} disabled={!enabled} onPress={send}
            style={{ width: 38, height: 38, borderRadius: 19, alignItems: "center", justifyContent: "center",
              backgroundColor: enabled ? colors.primary : colors.raised }}>
            <Icon name="send" size={18} color={enabled ? colors.onPrimary : colors.muted} strokeWidth={2.4} />
          </Pressable>
        </View>
      </View>
      {hasSubagents && <SubagentsSheet client={client} sessionId={session.sessionId} agentName={AGENTS[session.agent] ?? session.agent} visible={subagentsOpen} onClose={() => setSubagentsOpen(false)} />}
    </KeyboardSafe>
  );
}
