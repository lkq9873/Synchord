import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { BackHandler, View } from "react-native";
import type { PhoneConnection, PhoneConnectionView } from "../../../../packages/phone-client/connection";
import type { Gateway } from "../../../../packages/phone-client/gateway";
import type { Locale } from "../../../desktop/src/i18n";
import type { PhonePending } from "../../../desktop/src/phoneContract";
import { currentNotificationTarget } from "../../../../packages/phone-client/notification";
import type { NativePairing } from "../client/pairing";
import type { DesktopWay } from "../client/transport";
import { usePhoneConnection } from "../client/usePhoneConnection";
import { ShareInbox } from "../client/shares";
import { usePickerView } from "../client/usePickerRecovery";
import { useComposerForms, useJournalView } from "../client/useComposerJournal";
import { useNotificationGateway, useNotificationView } from "../client/useNativeNotifications";
import { sameNotificationOwner } from "../client/notificationRecord";
import { ChatsScreen } from "./Chats";
import { Conversation } from "./Conversation";
import { ConversationSettings, NewConversation } from "./Configuration";
import { DraftsSheet, JournalNotice, unresolvedCount } from "./Drafts";
import { ConversationActions } from "./ConversationActions";
import { Banner, Empty, IconButton } from "./kit";
import { PendingScreen, PendingCard } from "./Pending";
import { PickerOwnerContext } from "./PhotoAttachments";
import { RecoveryNotice, RecoveryReview } from "./PickerRecovery";
import { NotificationNotice, SettingsScreen } from "./Settings";
import { TurnErrorActions, type TurnErrorWays } from "./TurnNotices";
import { ShareNotices, ShareReview } from "./SharedContent";
import { BarHeader, folderName, TabBar, type Tab } from "./shell";
import { AGENTS, useStrings } from "./strings";
import { TasksScreen } from "./Tasks";
import { RunScreen } from "./Runs";
import { useTheme } from "./theme";
import { UsageRing, UsageSheet } from "./Usage";
import type { ContextReading } from "../../../desktop/src/contextUsage";

type Preferences = { locale: Locale; setLocale(value: Locale): void };

export function ConnectedWorkbench({ gateway, way, device, shares, forget, onRevoked, ...preferences }: Preferences & {
  gateway: Gateway; way: Pick<DesktopWay, "makeSocket" | "origin">; device: NativePairing; shares?: ShareInbox; forget(): Promise<void>; onRevoked(): void;
}) {
  const { client, view } = usePhoneConnection(gateway, device, way), revoked = useRef(false);
  useNotificationGateway(gateway, device, view.ready);
  // Revocation is shown, not acted on: drafts are erased only when the person
  // chooses to pair again.
  useEffect(() => { if (view.status === "revoked" && !revoked.current) { revoked.current = true; onRevoked(); } }, [view.status, onRevoked]);
  return <Workbench {...{ client, view, device, shares, forget, ...preferences }} />;
}

/** Layout B: four tabs; a conversation or a new one opens over them. */
export function Workbench({ client, view, device, shares, forget, locale, setLocale }: Preferences & {
  client: PhoneConnection; view: PhoneConnectionView; device: NativePairing; shares?: ShareInbox; forget(): Promise<void>;
}) {
  const strings = useStrings(), { colors } = useTheme();
  const { forms, binding } = useComposerForms(client, device);
  const journalView = useJournalView(binding);
  const remembered = useMemo(() => new Map<string, PhonePending>(), [client]);
  useSyncExternalStore(forms.subscribe, forms.snapshot, forms.snapshot);
  const inbox = useMemo(() => shares ?? new ShareInbox(), [shares]), shareView = useSyncExternalStore(inbox.subscribe, inbox.snapshot, inbox.snapshot);
  useEffect(() => {
    if (shareView.loaded && !shareView.busy && !shareView.saving && !shareView.problem && journalView.loaded)
      binding?.reconcileShares(shareView.entries.map((entry) => entry.receipt));
  }, [binding, shareView, journalView.loaded, journalView.saving]);
  const [reviewShare, setReviewShare] = useState(false), firstShare = shareView.entries[0];
  const recoveryView = usePickerView(), [reviewRecovery, setReviewRecovery] = useState(false);
  useEffect(() => { if (firstShare) { setReviewShare(true); setReviewRecovery(false); } }, [firstShare?.id]);
  useEffect(() => { if (recoveryView?.recovered) { setReviewRecovery(true); setReviewShare(false); } }, [recoveryView?.record?.id, recoveryView?.recovered]);

  const [tab, setTab] = useState<Tab>("conversations"), [selected, setSelected] = useState<string>();
  // A collaboration run's page, over the Tasks page it was opened from.
  const [selectedRun, setSelectedRun] = useState<string>();
  const [creating, setCreating] = useState(false), [configuring, setConfiguring] = useState(false), [drafts, setDrafts] = useState(false);
  const open = useCallback((id: string) => { setSelected(id); setCreating(false); setConfiguring(false); setTab("conversations"); }, []);
  const create = useCallback(() => { setCreating(true); setSelected(undefined); setConfiguring(false); setTab("conversations"); }, []);
  const back = useCallback(() => { if (configuring) setConfiguring(false); else if (creating) setCreating(false); else if (selected) setSelected(undefined); else setSelectedRun(undefined); }, [configuring, creating, selected]);
  useEffect(() => {
    const handle = BackHandler.addEventListener("hardwareBackPress", () => {
      if (selected || creating || configuring || selectedRun) { back(); return true; }
      if (tab !== "conversations") { setTab("conversations"); return true; }
      return false;
    });
    return () => handle.remove();
  }, [tab, selected, creating, configuring, selectedRun, back]);

  const state = view.state, session = state?.catalog?.sessions.find((item) => item.sessionId === selected), active = view.ready && state?.service.connected === true;
  const { notifications, notificationView } = useNotificationView(), openedNotification = useRef<string | undefined>(undefined);
  const [focusedRequest, setFocusedRequest] = useState<string>();
  // The conversation whose actions are open: from its header, or a long press in the list.
  const [managing, setManaging] = useState<string>();
  // The open conversation's context reading and its allowance sheet (the head's ring).
  const [reading, setReading] = useState<ContextReading>();
  const [usage, setUsage] = useState(false);
  useEffect(() => {
    setReading(undefined); setUsage(false);
    if (selected && client.snapshot().features?.includes("quota")) void client.conversations.loadQuota(selected).catch(() => undefined);
  }, [selected, client]);
  useEffect(() => {
    const target = notificationView.target;
    if (!notifications || !target || !sameNotificationOwner(device, notificationView.owner) || !view.ready || !state?.catalog || openedNotification.current === target.eventId) return;
    const available = currentNotificationTarget(target, state, Date.now());
    openedNotification.current = target.eventId;
    if (available) {
      setReviewShare(false); setReviewRecovery(false);
      open(target.sessionId);
      if (target.kind !== "turn_completed") { setFocusedRequest(target.requestId); setSelected(undefined); setTab("pending"); }
    }
    void notifications.opened(target.eventId, available).catch(() => undefined);
  }, [notifications, notificationView.target, notificationView.owner, device, view.ready, state, open]);
  const creation = forms.state("session.create");
  useEffect(() => {
    const entry = forms.state("session.create");
    const result = entry?.result as { sessionId?: string } | undefined;
    if (!entry?.pending && entry?.command?.status === "completed" && result?.sessionId) { forms.reset("session.create"); open(result.sessionId); }
  }, [forms, creation?.result, creation?.pending, open]);

  const pending = state?.pending ?? [];
  for (const item of pending) remembered.set(item.requestId, item);
  // The effect may dismiss a request before its HTTP acknowledgement arrives.
  // Keep its exact submitted decision accessible until the user resolves it.
  for (const [id, item] of remembered) if (!pending.some((entry) => entry.requestId === id) && !forms.locked(`${item.kind}:${id}`)) remembered.delete(id);
  const requests = [...remembered.values()];
  const sessions = (state?.catalog?.sessions ?? []).filter((entry) => !entry.archived).sort((a, b) => Number(b.favorite) - Number(a.favorite) || b.updatedAtUnixMs - a.updatedAtUnixMs);
  const managed = managing ? state?.catalog?.sessions.find((entry) => entry.sessionId === managing) : undefined;
  const common = { client, forms, active };
  // A failed turn's ways on the phone: its own sign-in (Settings' accounts) and the allowance sheet, where the desktop serves them.
  const features = view.features;
  const errorWays = useMemo<TurnErrorWays>(() => ({
    ...(features?.includes("accounts") ? { signIn: () => { setSelected(undefined); setTab("settings"); } } : {}),
    ...(features?.includes("quota") ? { allowance: () => setUsage(true) } : {}),
  }), [features]);
  const unresolved = unresolvedCount(binding);
  const host = new URL(device.origin).hostname.split(".")[0];

  const notices = (
    <>
      <JournalNotice binding={binding} />
      {unresolved > 0 && <Banner tone="warn" icon="alert" title={strings.drafts.banner(unresolved)} body={strings.drafts.bannerBody}
        action={{ label: strings.drafts.review, accessibilityLabel: strings.drafts.reviewLabel, onPress: () => setDrafts(true) }} />}
      <ShareNotices inbox={inbox} view={shareView} onReview={() => { setReviewRecovery(false); setReviewShare(true); }} />
      <RecoveryNotice onReview={() => { setReviewShare(false); setReviewRecovery(true); }} />
    </>
  );

  let screen;
  if (selected) {
    screen = (
      <View style={{ flex: 1 }}>
        <BarHeader title={session?.title || strings.common.untitled} agent={session?.agent} onBack={back} backLabel={strings.common.back}
          subtitle={session ? `${AGENTS[session.agent] ?? session.agent} · ${session.projectName ?? folderName(session.workspacePath)}` : undefined}
          actions={session && <>
            <UsageRing reading={reading} label={strings.usage.ring} onPress={() => setUsage(true)} />
            <IconButton icon="more" label={strings.manage.more} onPress={() => setManaging(session.sessionId)} />
          </>} />
        {session && usage && <UsageSheet client={client} sessionId={session.sessionId} agentName={AGENTS[session.agent] ?? session.agent} reading={reading} visible onClose={() => setUsage(false)} />}
        {session
          ? <TurnErrorActions.Provider value={errorWays}><Conversation key={selected} {...common} session={session} onSettings={() => setConfiguring(true)} onReading={setReading}
            notices={<>
              {/* What this conversation waits for, where it is being watched: a
                  question kept only under Pending left the open conversation
                  looking stuck (Grok Build's browser). */}
              {requests.filter((item) => item.request.sessionId === session.sessionId).map((item) => <PendingCard key={item.requestId} {...common} item={item} onOpen={open} />)}
              <JournalNotice binding={binding} /><RecoveryNotice onReview={() => { setReviewShare(false); setReviewRecovery(true); }} /></>} /></TurnErrorActions.Provider>
          : <Empty icon="clock" title={strings.chat.waitingForSession} />}
      </View>
    );
  } else if (selectedRun && state?.runs?.runs.some((run) => run.runId === selectedRun)) {
    screen = <RunScreen {...common} key={selectedRun} summary={state.runs.runs.find((run) => run.runId === selectedRun)!} onBack={back} onOpenConversation={open} />;
  } else if (creating && state?.catalog) {
    screen = <NewConversation {...common} catalog={state.catalog} onCreated={open} onBack={back} />;
  } else {
    screen = (
      <>
        <View style={{ flex: 1 }}>
          {tab === "conversations" && <ChatsScreen view={view} active={active} host={host} requests={requests} notices={notices} onManage={setManaging}
            onOpen={open} onCreate={create} onPending={() => setTab("pending")} onReconnect={() => client.reconnect()} />}
          {tab === "pending" && <PendingScreen {...common} requests={requests} focusedRequest={focusedRequest} ready={view.ready} connected={!!state?.service.connected} onOpen={open} />}
          {tab === "tasks" && <TasksScreen {...common} state={state} onOpen={open} onOpenRun={setSelectedRun} />}
          {tab === "settings" && <SettingsScreen {...{ client, device, forget, locale, setLocale, binding }} connected={active} onDrafts={() => setDrafts(true)} />}
        </View>
        <View style={{ paddingHorizontal: 12, gap: 8, paddingBottom: 8 }}><NotificationNotice /></View>
        <TabBar tab={tab} onTab={(next) => { setTab(next); if (next !== "pending") setFocusedRequest(undefined); }} pending={requests.length} />
      </>
    );
  }

  return (
    <PickerOwnerContext.Provider value={device}>
      <View style={{ flex: 1, backgroundColor: colors.bg }}>
        {screen}
        {selected && <ConversationSettings {...common} sessionId={selected} visible={configuring} onClose={() => setConfiguring(false)} />}
        <ShareReview visible={reviewShare} entry={firstShare} sessions={sessions} {...{ forms, inbox, active, binding }} owner={device}
          onLater={() => setReviewShare(false)} onAdded={(id) => { setReviewShare(false); open(id); }} />
        <RecoveryReview key={recoveryView?.record?.id ?? "unreadable"} {...{ sessions, forms, active }} owner={device} onRestored={open}
          visible={reviewRecovery} onClose={() => setReviewRecovery(false)} />
        <DraftsSheet binding={binding} sessions={state?.catalog?.sessions ?? []} active={active} visible={drafts} onClose={() => setDrafts(false)} onOpen={open} onCreate={create} />
        {managed && <ConversationActions {...common} key={managed.sessionId} session={managed} visible onClose={() => setManaging(undefined)}
          onDeleted={() => { if (selected === managed.sessionId) back(); }} />}
      </View>
    </PickerOwnerContext.Provider>
  );
}
