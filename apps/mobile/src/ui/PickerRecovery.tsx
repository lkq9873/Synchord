import { useState } from "react";
import { Image, ScrollView, View } from "react-native";
import type { PhoneForms } from "../../../../packages/phone-client/forms";
import type { PhoneSessionSummary } from "../../../desktop/src/phoneContract";
import type { ShareOwner } from "../client/shares";
import { RecoveryError, type RecoveryProblem } from "../client/pickerRecovery";
import { usePickerRecovery, usePickerView } from "../client/usePickerRecovery";
import { Banner, Button, Sheet, T } from "./kit";
import { Note } from "./shell";
import { useStrings } from "./strings";
import { useTheme } from "./theme";

export function RecoveryProblemText({ problem }: { problem?: RecoveryProblem }) {
  const strings = useStrings();
  return problem ? <Note icon="alert" tone="danger">{strings.recovery.problems[problem]}</Note> : null;
}

/** Before the desktop is connected: say so, and allow throwing it away. */
export function RecoveryWaiting() {
  const recovery = usePickerRecovery(), view = usePickerView(), strings = useStrings();
  if (!recovery || !view?.recovered) return null;
  return (
    <View style={{ gap: 8 }}>
      <Banner icon="image" title={strings.recovery.banner} body={strings.recovery.waitingBody}
        secondary={{ label: strings.recovery.discard, onPress: () => { void recovery.discard().catch(() => undefined); }, disabled: view.busy }} />
      <RecoveryProblemText problem={view.problem} />
    </View>
  );
}

/** On the conversation list: an interrupted picture selection to review. */
export function RecoveryNotice({ onReview }: { onReview(): void }) {
  const recovery = usePickerRecovery(), view = usePickerView(), strings = useStrings();
  if (!recovery || !view?.recovered) return null;
  return <Banner icon="image" title={strings.recovery.banner} body={strings.recovery.bannerBody}
    action={{ label: strings.recovery.review, accessibilityLabel: strings.recovery.reviewLabel, onPress: onReview }} />;
}

export function RecoveryReview({ sessions, owner, forms, active, onRestored, visible, onClose }: {
  sessions: PhoneSessionSummary[]; owner: ShareOwner; forms: PhoneForms; active: boolean; onRestored(id: string): void; visible: boolean; onClose(): void;
}) {
  const recovery = usePickerRecovery(), view = usePickerView(), strings = useStrings(), { colors } = useTheme();
  const [error, setError] = useState<RecoveryProblem>();
  const record = view?.record, session = sessions.find((s) => s.sessionId === record?.sessionId);
  if (!recovery || !view?.recovered) return null;
  const footer = (
    <>
      <RecoveryProblemText problem={error ?? view.problem} />
      <Button variant="primary" label={strings.recovery.restore} disabled={!active || !session || !record || view.busy} onPress={() => {
        if (!record || !session || !active) return;
        void recovery.stage(record.id, owner, forms).then((id) => { onClose(); onRestored(id); }, (cause) => setError(cause instanceof RecoveryError ? cause.reason : "storage"));
      }} />
      {record?.phase === "picking" && <Button label={strings.recovery.retryRead} disabled={view.busy} onPress={() => { setError(undefined); void recovery.resume(); }} />}
      <View style={{ flexDirection: "row", gap: 8 }}>
        <Button grow variant="ghost" label={strings.common.later} disabled={view.busy} onPress={onClose} />
        <Button grow variant="danger" label={strings.recovery.discard} disabled={view.busy}
          onPress={() => { void recovery.discard().then(onClose, () => setError("storage")); }} />
      </View>
    </>
  );
  return (
    <Sheet visible={visible} title={strings.recovery.title} onClose={onClose} closeLabel={strings.common.close} footer={footer}>
      <T variant="small" tone="muted">{strings.recovery.intro}</T>
      {record && (
        <View style={{ gap: 10 }}>
          <T variant="bodyStrong">{session?.title || record.sessionId}</T>
          {!!record.draft.prompt && <T selectable>{record.draft.prompt}</T>}
          {!!record.draft.photos.length && (
            <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 8 }}>
              {record.draft.photos.map((photo) => (
                <View key={photo.id} style={{ width: 120, gap: 4 }}>
                  <Image source={{ uri: `data:${photo.attachment.media_type};base64,${photo.attachment.data_base64}` }} accessibilityLabel={photo.attachment.name}
                    resizeMode="cover" resizeMethod="resize" style={{ height: 90, width: 120, borderRadius: 8, backgroundColor: colors.sunken }} />
                  <T variant="caption" tone="muted" lines={1}>{photo.attachment.name}</T>
                </View>
              ))}
            </ScrollView>
          )}
          {record.phase === "picking" && <Note icon="clock">{strings.recovery.picking}</Note>}
          {!session && <Note icon="alert">{strings.recovery.missing}</Note>}
        </View>
      )}
    </Sheet>
  );
}
