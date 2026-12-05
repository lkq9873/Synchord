import type { ReactNode } from "react";
import { Pressable, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { PhoneForms } from "../../../../packages/phone-client/forms";
import { AgentAvatar, Icon, type IconName } from "./icons";
import { Button, IconButton, T } from "./kit";
import { useLocale, useStrings } from "./strings";
import { serviceMessage } from "../../../desktop/src/serviceText";
import { type, useTheme } from "./theme";

/** A root screen's title, with what it is connected to beneath it. */
export function LargeHeader({ title, subtitle, actions }: { title: string; subtitle?: ReactNode; actions?: ReactNode }) {
  const { colors } = useTheme();
  return (
    <View style={{ flexDirection: "row", alignItems: "center", paddingTop: 10, paddingBottom: 8, paddingLeft: 20, paddingRight: 12, gap: 4 }}>
      <View style={{ flex: 1, minWidth: 0 }}>
        <Text accessibilityRole="header" numberOfLines={1} style={[type.display, { color: colors.text }]}>{title}</Text>
        {subtitle}
      </View>
      {actions}
    </View>
  );
}

/** A pushed screen's bar: back, what it is about, and its own actions. */
export function BarHeader({ title, subtitle, agent, onBack, backLabel, actions }: {
  title: string; subtitle?: string; agent?: string; onBack(): void; backLabel: string; actions?: ReactNode;
}) {
  const { colors } = useTheme();
  return (
    <View style={{ borderBottomWidth: 1, borderBottomColor: colors.line, backgroundColor: colors.bg }}>
      <View style={{ flexDirection: "row", alignItems: "center", minHeight: 56, paddingLeft: 4, paddingRight: 8, gap: 6 }}>
        <IconButton icon="back" label={backLabel} onPress={onBack} />
        {agent && <AgentAvatar agent={agent} size={32} />}
        <View style={{ flex: 1, minWidth: 0, marginLeft: agent ? 4 : 0 }}>
          <Text accessibilityRole="header" numberOfLines={1} style={[type.title, { color: colors.text }]}>{title}</Text>
          {!!subtitle && <Text numberOfLines={1} style={[type.caption, { color: colors.muted }]}>{subtitle}</Text>}
        </View>
        {actions}
      </View>
    </View>
  );
}

/** "● Connected · desktop" under a title: the connection at a glance. */
export function ConnectionLine({ ok, label }: { ok: boolean; label: string }) {
  const { colors } = useTheme();
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 6, marginTop: 2 }}>
      <View style={{ width: 7, height: 7, borderRadius: 4, backgroundColor: ok ? colors.success : colors.warning }} />
      <Text numberOfLines={1} style={[type.small, { color: colors.muted, flexShrink: 1 }]}>{label}</Text>
    </View>
  );
}

export type Tab = "conversations" | "pending" | "tasks" | "settings";
export function TabBar({ tab, onTab, pending }: { tab: Tab; onTab(tab: Tab): void; pending: number }) {
  const strings = useStrings(), { colors } = useTheme(), insets = useSafeAreaInsets();
  const tabs: Array<{ id: Tab; label: string; icon: IconName }> = [
    { id: "conversations", label: strings.tabs.chats, icon: "chats" }, { id: "pending", label: strings.tabs.pending, icon: "inbox" },
    { id: "tasks", label: strings.tabs.tasks, icon: "tasks" }, { id: "settings", label: strings.tabs.settings, icon: "settings" },
  ];
  return (
    <View accessibilityRole="tablist" style={{ flexDirection: "row", paddingTop: 6, paddingBottom: Math.max(insets.bottom, 6), paddingHorizontal: 6,
      backgroundColor: colors.nav, borderTopWidth: 1, borderTopColor: colors.navLine }}>
      {tabs.map((item) => {
        const on = item.id === tab;
        return (
          <Pressable key={item.id} accessibilityRole="tab" accessibilityLabel={item.label} accessibilityState={{ selected: on }} onPress={() => onTab(item.id)}
            style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 3, minHeight: 52 }}>
            <View>
              <Icon name={item.icon} size={23} color={on ? colors.text : colors.muted} strokeWidth={on ? 2.2 : 1.8} />
              {item.id === "pending" && pending > 0 && (
                <View style={{ position: "absolute", top: -5, right: -10, minWidth: 18, height: 18, paddingHorizontal: 5, borderRadius: 9,
                  backgroundColor: colors.warning, borderWidth: 2, borderColor: colors.nav, alignItems: "center", justifyContent: "center" }}>
                  <Text style={{ fontSize: 10.5, fontWeight: "700", color: colors.bg }}>{pending > 99 ? "99+" : pending}</Text>
                </View>
              )}
            </View>
            <Text style={[type.caption, { color: on ? colors.text : colors.muted, fontWeight: on ? "700" : "400" }]}>{item.label}{item.id === "pending" && pending ? ` ${pending}` : ""}</Text>
          </Pressable>
        );
      })}
    </View>
  );
}

/**
 * Where a submitted request stands, in one line, with the only two moves an
 * uncertain one allows: send the very same request again, or say the state
 * has been checked and a new decision may be made.
 */
export function CommandStatus({ formKey, forms, active }: { formKey: string; forms: PhoneForms; active: boolean }) {
  const strings = useStrings(), locale = useLocale(), { colors } = useTheme();
  const entry = forms.state(formKey), status = entry?.command?.status;
  const result = entry?.result as { accepted?: boolean; cancelled?: boolean } | undefined;
  const refused = status === "completed" && !!result && typeof result === "object" && (result.accepted === false || result.cancelled === false);
  const notSaved = !!entry?.error && /^Saved drafts: (storage|invalid|limit)$/.test(entry.error);
  const message = entry?.pending ? strings.command.waiting : status === "unknown" ? strings.command.unknown
    : notSaved ? strings.command.notSaved : refused ? strings.command.refused
    // What the desktop or the service said, in the reader's language where it is known.
    : entry?.error != null ? serviceMessage(locale, entry.error) : status === "retryable" ? strings.command.retryable : undefined;
  if (!message) return null;
  const quiet = !!entry?.pending;
  const offerRetry = status === "retryable", offerCheck = status === "unknown" || status === "retryable" || refused;
  return (
    <View style={{ gap: 8 }}>
      <View style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
        <Icon name={quiet ? "clock" : "alert"} size={16} color={quiet ? colors.muted : colors.danger} />
        <Text accessibilityRole={quiet ? undefined : "alert"} style={[type.small, { flex: 1, color: quiet ? colors.muted : colors.danger }]}>{message}</Text>
      </View>
      {(offerRetry || offerCheck) && (
        <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
          {offerRetry && <Button small variant="secondary" icon="refresh" label={strings.command.retry} disabled={!active || entry?.pending}
            onPress={() => { void forms.retry(formKey).catch(() => undefined); }} />}
          {offerCheck && <Button small variant="text" label={strings.command.checkedShort} accessibilityLabel={strings.command.checked} disabled={!active || entry?.pending}
            onPress={() => forms.reset(formKey, true)} />}
        </View>
      )}
    </View>
  );
}

/** A short note in the muted colour, with an optional icon. */
export function Note({ icon, children, tone = "muted" }: { icon?: IconName; children: ReactNode; tone?: "muted" | "danger" | "warning" }) {
  const { colors } = useTheme();
  const color = tone === "danger" ? colors.danger : tone === "warning" ? colors.warningText : colors.muted;
  return (
    <View style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
      {icon && <Icon name={icon} size={15} color={color} />}
      <Text accessibilityRole={tone === "danger" ? "alert" : undefined} style={[type.small, { flex: 1, color }]}>{children}</Text>
    </View>
  );
}

/** The last segment of a workspace path: what the desktop calls the project. */
export function folderName(path: string): string {
  const parts = path.split(/[\\/]+/).filter(Boolean);
  return parts.at(-1) ?? path;
}
