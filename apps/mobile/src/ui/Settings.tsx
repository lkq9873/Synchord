import { useState } from "react";
import { Linking, Platform, ScrollView, View } from "react-native";
import type { Locale } from "../../../desktop/src/i18n";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import type { NativePairing } from "../client/pairing";
import type { ComposerBinding } from "../client/composerJournal";
import { useNotificationView } from "../client/useNativeNotifications";
import app from "../../app.json";
import { AccountsSection } from "./Accounts";
import { Icon } from "./icons";
import { Banner, Confirm, Group, Row, SectionLabel, Segmented, Switch, T } from "./kit";
import { composerRows, unresolvedCount } from "./Drafts";
import { LargeHeader, Note } from "./shell";
import { LOCALES, useStrings } from "./strings";
import { useTheme } from "./theme";

export function SettingsScreen({ client, device, forget, locale, setLocale, connected, binding, onDrafts }: {
  client: PhoneConnection; device: NativePairing; forget(): Promise<void>; locale: Locale; setLocale(value: Locale): void;
  connected: boolean; binding?: ComposerBinding; onDrafts(): void;
}) {
  const strings = useStrings(), { colors } = useTheme();
  const [confirm, setConfirm] = useState(false), [busy, setBusy] = useState(false);
  const host = new URL(device.origin).hostname;
  const drafts = binding ? composerRows(binding).length : 0, unresolved = unresolvedCount(binding);
  return (
    <ScrollView contentContainerStyle={{ paddingBottom: 28 }}>
      <LargeHeader title={strings.settings.title} />
      <View style={{ paddingHorizontal: 16 }}>
        <SectionLabel>{strings.settings.desktop}</SectionLabel>
        <Group>
          <Row first icon="monitor" title={host.split(".")[0] || host} subtitle={device.relay ? `${strings.pairing.viaRelay} · ${host}` : device.origin}
            right={<View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <View style={{ width: 7, height: 7, borderRadius: 4, backgroundColor: connected ? colors.success : colors.warning }} />
              <T variant="small" tone={connected ? "success" : "muted"}>{connected ? strings.connection.connected : strings.connection.connecting}</T>
            </View>} />
          <Row icon="refresh" title={strings.settings.reconnect} onPress={() => client.reconnect()} />
        </Group>

        <AccountsSection client={client} connected={connected} />

        <SectionLabel>{strings.notify.title}</SectionLabel>
        <NotificationSettings />

        <SectionLabel>{strings.settings.general}</SectionLabel>
        <Group>
          <Row first icon="languages" title={strings.settings.language}
            right={<Segmented label={strings.settings.language} value={locale} onChange={setLocale} options={LOCALES} />} />
          <Row icon="pencil" title={strings.settings.drafts} subtitle={strings.settings.draftsSummary(drafts, unresolved)} onPress={onDrafts}
            right={<Icon name="chevronRight" size={18} color={colors.muted} />} />
        </Group>

        <View style={{ height: 18 }} />
        <Group>
          <Row first icon="logout" title={strings.settings.forget} danger onPress={() => setConfirm(true)} />
        </Group>
        <T variant="caption" tone="muted" style={{ textAlign: "center", paddingTop: 18 }}>
          {strings.settings.about(app.expo.version, String(Platform.OS === "android" ? Platform.constants.Release : Platform.OS))}
        </T>
      </View>
      <Confirm visible={confirm} title={strings.settings.forgetTitle} body={strings.settings.forgetBody} confirmLabel={strings.settings.forget}
        cancelLabel={strings.common.cancel} danger busy={busy} onCancel={() => setConfirm(false)}
        onConfirm={() => { setBusy(true); void forget().finally(() => { setBusy(false); setConfirm(false); }); }} />
    </ScrollView>
  );
}

/** Opening a notification that could not be opened, or one still being checked. */
export function NotificationNotice() {
  const strings = useStrings(), { notifications, notificationView: v } = useNotificationView();
  if (!notifications) return null;
  return (
    <>
      {v.notice && <Banner icon="bell" title={strings.notify.notices[v.notice]} onDismiss={() => notifications.dismissNotice()} dismissLabel={strings.common.dismiss} />}
      {v.pending && !v.target && <Banner icon="clock" title={strings.notify.checkingNotice}
        action={{ label: strings.common.retry, onPress: () => notifications.refresh(), disabled: v.busy }} />}
    </>
  );
}

export function NotificationSettings() {
  const strings = useStrings(), { notifications, notificationView: v } = useNotificationView();
  const [confirmReset, setConfirmReset] = useState(false);
  const problem = v.problem ? strings.notify.problems[v.problem] : undefined;
  const blocked = !notifications || !v.loaded || !v.connected
    || ["app_configuration", "desktop_configuration", "desktop_unavailable", "project_mismatch", "storage", "other_pairing", "unsupported", "revoked"].includes(v.problem ?? "");
  const run = (action: () => Promise<void>) => { void action().catch(() => undefined); };
  const state = v.stopping ? strings.notify.stopping : v.registered ? strings.notify.registered : v.enabled ? strings.notify.selected : strings.notify.off;
  const turnOffBlocked = !v.loaded || ["storage", "other_pairing"].includes(v.problem ?? "");
  return (
    <View style={{ gap: 10 }}>
      <Group>
        <Row first icon="bell" title={strings.notify.enabled} subtitle={state}
          right={<Switch label={strings.notify.enabled} value={v.enabled && !v.stopping}
            disabled={v.enabled ? turnOffBlocked : blocked || v.busy}
            onChange={(value) => value ? run(() => notifications!.enable()) : run(() => notifications!.disable())} />} />
        {v.enabled && (["approval", "input", "turnCompleted"] as const).map((key) => (
          <Row key={key} inset title={strings.notify[key]}
            right={<Switch label={strings.notify[key]} value={v.preferences[key]} disabled={blocked || v.busy}
              onChange={(value) => run(() => notifications!.preferences({ ...v.preferences, [key]: value }))} />} />
        ))}
      </Group>
      {v.stopping && <Banner icon="clock" title={strings.notify.stopping} action={{ label: strings.notify.retryStop, onPress: () => notifications?.refresh(), disabled: v.busy }} />}
      {problem && (
        <Banner tone="warn" icon="alert" title={problem}
          action={v.problem === "permission" || v.problem === "permission_blocked" ? { label: strings.notify.openSystem, onPress: () => { void Linking.openSettings().catch(() => undefined); } }
            : ["desktop_configuration", "desktop_unavailable", "project_mismatch", "unsupported"].includes(v.problem ?? "") ? { label: strings.notify.check, onPress: () => notifications?.refresh(), disabled: !v.connected || v.busy }
              : v.enabled && !v.registered && v.problem !== "storage" && v.problem !== "other_pairing" ? { label: strings.notify.retryEnable, onPress: () => run(() => notifications!.enable()), disabled: blocked || v.busy }
                : undefined}
          secondary={v.problem === "storage" || v.problem === "other_pairing" ? { label: strings.notify.reset, onPress: () => setConfirmReset(true) } : undefined} />
      )}
      {!v.connected && !!v.projectId && <Note icon="wifiOff">{strings.notify.waitingDesktop}</Note>}
      <Note icon="info">{strings.notify.intro}</Note>
      {(v.projectId || v.desktopProjectId) && <T variant="caption" tone="muted" style={{ paddingHorizontal: 4 }}>{strings.notify.projects(v.projectId, v.desktopProjectId)}</T>}
      <Confirm visible={confirmReset} title={strings.notify.resetTitle} body={strings.notify.resetBody} confirmLabel={strings.notify.resetConfirm}
        cancelLabel={strings.common.cancel} danger busy={v.busy} onCancel={() => setConfirmReset(false)}
        onConfirm={() => run(async () => { await notifications!.reset(); setConfirmReset(false); })} />
    </View>
  );
}
