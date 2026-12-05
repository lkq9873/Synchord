import { useEffect, useState, useSyncExternalStore } from "react";
import { Image, Pressable, ScrollView, View } from "react-native";
import type { PhoneSessionSummary } from "../../../desktop/src/phoneContract";
import type { PhoneForms } from "../../../../packages/phone-client/forms";
import { formatAttachmentSize } from "../../../desktop/src/attachments";
import { ShareError, type ShareInbox, type SharedEntry, type ShareOwner, type ShareProblem, type ShareView } from "../client/shares";
import { usePickerRecovery, usePickerView } from "../client/usePickerRecovery";
import type { ComposerBinding } from "../client/composerJournal";
import { AgentAvatar, Icon } from "./icons";
import { Banner, Button, Sheet, Spinner, T } from "./kit";
import { folderName, Note } from "./shell";
import { AGENTS, useStrings } from "./strings";
import { useTheme } from "./theme";

export function ShareProblemText({ problem }: { problem?: ShareProblem }) {
  const strings = useStrings();
  return problem ? <Note icon="alert" tone="danger">{strings.shares.problems[problem]}</Note> : null;
}

/** Saving/receiving trouble, with its retry and, for unreadable storage, erasing. */
export function ShareStorage({ inbox, view }: { inbox: ShareInbox; view: ShareView }) {
  const strings = useStrings();
  if (!view.problem && !view.saving) return null;
  return (
    <View style={{ gap: 8 }}>
      <ShareProblemText problem={view.problem} />
      {view.saving && <Note icon="clock">{strings.shares.saving}</Note>}
      {view.problem && (
        <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
          <Button small icon="refresh" label={view.problem === "intake" ? strings.shares.retryReceive : strings.shares.retryStore} disabled={view.busy || view.saving}
            onPress={() => { void inbox.retry().catch(() => undefined); }} />
          {!view.loaded && <Button small variant="text" label={strings.shares.eraseUnreadable} disabled={view.busy}
            onPress={() => { void Promise.resolve(inbox.discardAll()).catch(() => undefined); }} />}
        </View>
      )}
    </View>
  );
}

/**
 * Before the desktop is connected: what has been received and the way to
 * throw it away. Choosing a conversation waits for the connection.
 */
export function ShareWaiting({ inbox, view }: { inbox: ShareInbox; view: ShareView }) {
  const strings = useStrings();
  if (!view.entries.length && !view.notice && !view.problem && !view.saving) return null;
  return (
    <View style={{ gap: 8 }}>
      {!!view.entries.length && <Banner icon="share" title={strings.shares.banner(view.entries.length)} body={strings.shares.waitingBody}
        secondary={{ label: strings.shares.discardAll, onPress: () => { void Promise.resolve(inbox.discardAll()).catch(() => undefined); }, disabled: view.busy }} />}
      <ShareStorage inbox={inbox} view={view} />
      {view.notice && <Banner tone="warn" icon="alert" title={strings.shares.problems[view.notice]} onDismiss={() => inbox.clearNotice()} dismissLabel={strings.common.dismiss} />}
    </View>
  );
}

/** On the conversation list: shares to place, and anything that went wrong. */
export function ShareNotices({ inbox, view, onReview }: { inbox: ShareInbox; view: ShareView; onReview(): void }) {
  const strings = useStrings();
  return (
    <>
      {!!view.entries.length && <Banner icon="share" title={strings.shares.banner(view.entries.length)} body={strings.shares.bannerBody}
        action={{ label: strings.shares.choose, accessibilityLabel: `${strings.shares.title} (${view.entries.length})`, onPress: onReview }} />}
      {view.notice && <Banner tone="warn" icon="alert" title={strings.shares.problems[view.notice]} onDismiss={() => inbox.clearNotice()} dismissLabel={strings.common.dismiss} />}
      {(view.problem || view.saving) && <View style={{ paddingHorizontal: 4 }}><ShareStorage inbox={inbox} view={view} /></View>}
    </>
  );
}

/** Review and target selection only. No send, pairing, URL resolve or navigation
 * to a shared URL can happen here. The normal composer remains the sender. */
export function ShareReview({ visible, entry, sessions, forms, inbox, owner, active, binding, onLater, onAdded }: {
  visible: boolean; entry?: SharedEntry; sessions: PhoneSessionSummary[]; forms: PhoneForms; inbox: ShareInbox; owner: ShareOwner; active: boolean; binding?: ComposerBinding; onLater(): void; onAdded(sessionId: string): void;
}) {
  const strings = useStrings(), { colors, radius } = useTheme();
  const [target, setTarget] = useState(""), [error, setError] = useState<ShareProblem>(), [busy, setBusy] = useState(false);
  const view = useSyncExternalStore(inbox.subscribe, inbox.snapshot, inbox.snapshot);
  const recovery = usePickerRecovery(); usePickerView();
  useEffect(() => { setTarget(entry?.target?.sessionId ?? ""); setError(undefined); }, [entry?.id, entry?.target?.sessionId]);
  const session = sessions.find((candidate) => candidate.sessionId === target);
  const add = async (checked = false) => {
    if (!entry || !session || !active || busy || view.busy) return;
    setBusy(true); setError(undefined);
    try {
      if (!binding?.hasShare(entry.receipt, session.sessionId) && (recovery?.snapshot().busy || recovery?.blocks(session.sessionId))) throw new ShareError("locked");
      await inbox.stage(entry.id, owner, session.sessionId, forms, binding, checked); onAdded(session.sessionId);
    } catch (cause) { setError(cause instanceof ShareError ? cause.reason : "storage"); }
    finally { setBusy(false); }
  };
  const close = () => { if (!busy && !view.busy) onLater(); };
  const footer = (
    <>
      <ShareProblemText problem={error} />
      <Button variant="primary" icon="plus" label={strings.shares.add} disabled={!active || !session || entry?.status !== "ready" || busy || view.busy || !view.loaded} onPress={() => { void add(); }} />
      {error === "changed" && <Button label={strings.shares.checkedRetry} disabled={!active || !session || busy || view.busy} onPress={() => { void add(true); }} />}
      <View style={{ flexDirection: "row", gap: 8 }}>
        <Button grow variant="ghost" label={strings.common.later} disabled={busy || view.busy} onPress={onLater} />
        <Button grow variant="danger" label={strings.shares.discard} disabled={busy || view.busy}
          onPress={() => { if (entry) void Promise.resolve(inbox.discard(entry.id)).catch((cause) => setError(cause instanceof ShareError ? cause.reason : "storage")); }} />
      </View>
    </>
  );
  return (
    <Sheet visible={visible && !!entry} title={strings.shares.title} onClose={close} closeLabel={strings.common.close} footer={footer} full>
      <T variant="small" tone="muted">{strings.shares.intro}</T>
      <ShareStorage inbox={inbox} view={view} />
      {entry?.status === "preparing" && <View style={{ flexDirection: "row", gap: 8, alignItems: "center" }}><Spinner label={strings.shares.preparingLabel} /><T variant="small" tone="muted">{strings.shares.preparing}</T></View>}
      <ShareProblemText problem={entry?.error} />
      {(!!entry?.draft?.prompt || !!entry?.draft?.photos.length) && (
        <View style={{ gap: 10, padding: 12, borderRadius: radius.md, backgroundColor: colors.card, borderWidth: 1, borderColor: colors.line }}>
          {!!entry?.draft?.prompt && <T selectable lines={8}>{entry.draft.prompt}</T>}
          {!!entry?.draft?.photos.length && (
            <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 8 }}>
              {entry.draft.photos.map((photo) => (
                <View key={photo.id} style={{ width: 110, gap: 4 }}>
                  <Image source={{ uri: `data:${photo.attachment.media_type};base64,${photo.attachment.data_base64}` }} accessibilityLabel={photo.attachment.name}
                    style={{ height: 82, width: 110, borderRadius: 8, backgroundColor: colors.sunken }} resizeMode="cover" resizeMethod="resize" />
                  <T variant="caption" tone="muted" lines={1}>{photo.attachment.name} · {formatAttachmentSize(photo.bytes)}</T>
                </View>
              ))}
            </ScrollView>
          )}
        </View>
      )}
      {!!entry?.draft?.photos.length && <Note icon="info">{strings.shares.captionNote}</Note>}
      {entry?.target && <Note icon="info">{strings.shares.originalTarget}</Note>}
      {!active && <Note icon="wifiOff">{strings.shares.waitDesktop}</Note>}
      {entry?.status === "ready" && (
        <View style={{ gap: 8 }}>
          <T variant="label" tone="text2">{strings.shares.target}</T>
          {!sessions.length && <Note>{strings.shares.noConversations}</Note>}
          {sessions.map((item) => {
            const on = item.sessionId === target, fixed = !!entry.target && item.sessionId !== entry.target.sessionId;
            return (
              <Pressable key={item.sessionId} accessibilityRole="radio" accessibilityLabel={item.title || strings.common.untitled} accessibilityState={{ checked: on, disabled: busy || view.busy || fixed }}
                disabled={busy || view.busy || fixed} onPress={() => { setTarget(item.sessionId); setError(undefined); }}
                style={{ flexDirection: "row", alignItems: "center", gap: 12, padding: 10, borderRadius: radius.md, borderWidth: 1,
                  borderColor: on ? colors.text : colors.line, backgroundColor: on ? colors.raised : colors.card, opacity: fixed ? 0.4 : 1 }}>
                <AgentAvatar agent={item.agent} size={32} />
                <View style={{ flex: 1, minWidth: 0 }}>
                  <T variant="bodyStrong" lines={1}>{item.title || strings.common.untitled}</T>
                  <T variant="caption" tone="muted" lines={1}>{`${AGENTS[item.agent] ?? item.agent} · ${item.projectName ?? folderName(item.workspacePath)}`}</T>
                </View>
                {on && <Icon name="check" size={18} strokeWidth={2.4} />}
              </Pressable>
            );
          })}
        </View>
      )}
    </Sheet>
  );
}
