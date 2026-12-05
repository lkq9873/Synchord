import { createContext, useContext, useLayoutEffect, useRef, useState } from "react";
import { Image, Pressable, ScrollView, View } from "react-native";
import type { PhoneForms } from "../../../../packages/phone-client/forms";
import { PhoneImageError, phoneImages } from "../../../../packages/phone-client/images";
import type { ComposerDraft } from "../client/photos";
import { usePickerRecovery, usePickerView } from "../client/usePickerRecovery";
import { RecoveryError, type RecoveryProblem } from "../client/pickerRecovery";
import type { ShareOwner } from "../client/shares";
import { Icon } from "./icons";
import { useText } from "./strings";
import { useTheme } from "./theme";

export const PickerOwnerContext = createContext<ShareOwner | undefined>(undefined);
const empty: ComposerDraft = { prompt: "", photos: [] };

/**
 * Choosing a photo for a conversation's draft. The original draft is saved
 * before the system picker opens, so a picture chosen while Android had to
 * restart the app can still be restored to the conversation it was for.
 */
export function usePhotoPicker({ forms, formKey, allowed, active, onPicking }: {
  forms: PhoneForms; formKey: string; allowed: boolean; active: boolean; onPicking(value: boolean): void;
}) {
  const text = useText().phone.session;
  const [error, setError] = useState<string>(), [picking, setPicking] = useState(false), [recoveryProblem, setRecoveryProblem] = useState<RecoveryProblem>();
  const lifetime = useRef({ live: true, busy: false });
  const recovery = usePickerRecovery(), recoveryView = usePickerView(), owner = useContext(PickerOwnerContext);
  const blocked = !!recovery && (!recoveryView?.loaded || !!recoveryView.busy || !!recoveryView.record || !!recoveryView.problem);
  useLayoutEffect(() => {
    const current = { live: true, busy: false }; lifetime.current = current;
    return () => { current.live = false; };
  }, [formKey, forms]);
  const choose = async () => {
    const current = lifetime.current;
    if (current.busy || !current.live || !allowed || !active || forms.locked(formKey) || blocked) return;
    current.busy = true; setPicking(true); onPicking(true); setError(undefined); setRecoveryProblem(undefined);
    let ticket: string | undefined;
    try {
      if (recovery) {
        if (!owner || !formKey.startsWith("send:")) throw new RecoveryError("owner");
        ticket = await recovery.begin(owner, formKey.slice(5), forms.draft<ComposerDraft>(formKey, empty));
        if (!current.live) { recovery.release(ticket); return; }
      }
      // Lazy native module import: no system selector runs during mount/replay.
      const { selectPhoto } = await import("../client/photos");
      const photo = await selectPhoto();
      if (recovery && ticket) {
        await recovery.finish(ticket, photo, forms.draft<ComposerDraft>(formKey, empty));
        if (current.live && !forms.locked(formKey)) await recovery.stage(ticket, owner!, forms, () => current.live);
        else recovery.release(ticket);
        return;
      }
      if (!current.live || forms.locked(formKey) || !photo) return;
      // Opening the picker legitimately backgrounds the app. Do not bind its
      // local draft to a socket generation, or to another screen's session.
      const latest = forms.draft<ComposerDraft>(formKey, empty);
      const photos = [...latest.photos, photo]; phoneImages(photos.map((entry) => entry.attachment));
      forms.edit(formKey, { ...latest, photos });
    } catch (cause) {
      if (ticket) recovery?.release(ticket, cause instanceof RecoveryError ? cause.reason : "photo");
      if (current.live && cause instanceof RecoveryError) setRecoveryProblem(cause.reason);
      else if (current.live) setError(cause instanceof PhoneImageError
        ? cause.reason === "count" ? text.photosCount : cause.reason === "total" ? text.photosTotal : cause.reason === "tooLarge" ? text.photoTooLarge : text.photoUnreadable
        : cause instanceof Error && cause.name === "PhotoPickerBusy" ? text.photoPickerBusy : cause instanceof Error ? cause.message : text.photoUnreadable);
    } finally { current.busy = false; if (current.live) { setPicking(false); onPicking(false); } }
  };
  return { choose, picking, blocked, error, recoveryProblem };
}

/** The draft's pictures, each with its own remove control. */
export function PhotoStrip({ forms, formKey, draft, disabled }: { forms: PhoneForms; formKey: string; draft: ComposerDraft; disabled: boolean }) {
  const text = useText().phone.session, { colors, radius } = useTheme();
  if (!draft.photos.length) return null;
  return (
    <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 8, paddingHorizontal: 4, paddingBottom: 8 }}>
      {draft.photos.map((photo) => (
        <View key={photo.id} style={{ width: 68, height: 68 }}>
          <Image accessibilityLabel={photo.attachment.name} source={{ uri: `data:${photo.attachment.media_type};base64,${photo.attachment.data_base64}` }}
            resizeMode="cover" resizeMethod="resize" style={{ width: 68, height: 68, borderRadius: radius.md, backgroundColor: colors.sunken }} />
          <Pressable accessibilityRole="button" accessibilityLabel={`${text.removePhoto}: ${photo.attachment.name}`} accessibilityState={{ disabled }} disabled={disabled} hitSlop={6}
            onPress={() => { const latest = forms.draft<ComposerDraft>(formKey, empty); forms.edit(formKey, { ...latest, photos: latest.photos.filter((entry) => entry.id !== photo.id) }); }}
            style={{ position: "absolute", top: -6, right: -6, width: 22, height: 22, borderRadius: 11, backgroundColor: colors.text, alignItems: "center", justifyContent: "center",
              borderWidth: 2, borderColor: colors.bg, opacity: disabled ? 0.4 : 1 }}>
            <Icon name="x" size={12} color={colors.bg} strokeWidth={3} />
          </Pressable>
        </View>
      ))}
    </ScrollView>
  );
}
