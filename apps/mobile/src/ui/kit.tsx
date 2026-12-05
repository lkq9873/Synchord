import { Component, type ReactNode } from "react";
import { ActivityIndicator, Modal, Pressable, ScrollView, Switch as NativeSwitch, Text, TextInput, View,
  type StyleProp, type TextInputProps, type TextStyle, type ViewStyle } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { Icon, type IconName } from "./icons";
import { useStrings } from "./strings";
import { makeStyles, type, useTheme } from "./theme";

/** Text in the type scale, coloured by role. */
export function T({ children, variant = "body", tone = "text", style, lines, selectable }: {
  children?: ReactNode; variant?: keyof typeof type; tone?: "text" | "text2" | "muted" | "danger" | "success" | "warning";
  style?: StyleProp<TextStyle>; lines?: number; selectable?: boolean;
}) {
  const { colors } = useTheme();
  const color = tone === "danger" ? colors.danger : tone === "success" ? colors.successText : tone === "warning" ? colors.warningText : colors[tone];
  return <Text selectable={selectable} numberOfLines={lines} style={[type[variant], { color }, style]}>{children}</Text>;
}

export function IconButton({ icon, label, onPress, disabled = false, tone = "plain", size = 40 }: {
  icon: IconName; label: string; onPress(): void; disabled?: boolean; tone?: "plain" | "primary"; size?: number;
}) {
  const { colors } = useTheme();
  const primary = tone === "primary";
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={label} accessibilityState={{ disabled }} disabled={disabled} onPress={onPress} hitSlop={4}
      style={({ pressed }) => [{ width: size, height: size, borderRadius: size / 2, alignItems: "center", justifyContent: "center",
        backgroundColor: primary ? colors.primary : pressed ? colors.raised : "transparent", opacity: disabled ? 0.4 : pressed && primary ? 0.85 : 1 }]}>
      <Icon name={icon} size={primary ? 20 : 22} color={primary ? colors.onPrimary : colors.text2} strokeWidth={primary ? 2.3 : 1.9} />
    </Pressable>
  );
}

type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "text";
export function Button({ label, onPress, variant = "secondary", icon, disabled = false, accessibilityLabel, small = false, grow = false, busy = false }: {
  label: string; onPress(): void; variant?: ButtonVariant; icon?: IconName; disabled?: boolean; accessibilityLabel?: string;
  small?: boolean; grow?: boolean; busy?: boolean;
}) {
  const { colors, radius } = useTheme();
  const look: Record<ButtonVariant, { bg: string; fg: string; line?: string }> = {
    primary: { bg: colors.primary, fg: colors.onPrimary },
    secondary: { bg: colors.secondary, fg: colors.onSecondary, line: colors.secondaryLine },
    ghost: { bg: "transparent", fg: colors.text },
    danger: { bg: colors.dangerSoft, fg: colors.danger },
    text: { bg: "transparent", fg: colors.text2 },
  };
  const { bg, fg, line } = look[variant];
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={accessibilityLabel ?? label} accessibilityState={{ disabled, busy }} disabled={disabled} onPress={onPress}
      style={({ pressed }) => [{ minHeight: small ? 34 : 44, paddingHorizontal: variant === "text" ? 8 : small ? 12 : 16, borderRadius: radius.md,
        flexDirection: "row", alignItems: "center", justifyContent: "center", gap: 7, backgroundColor: bg,
        borderWidth: line ? 1 : 0, borderColor: line, opacity: disabled ? 0.4 : pressed ? 0.75 : 1 }, grow && { flex: 1 }]}>
      {busy ? <ActivityIndicator size="small" color={fg} /> : icon ? <Icon name={icon} size={small ? 16 : 18} color={fg} strokeWidth={2.1} /> : null}
      <Text numberOfLines={1} style={[small ? type.smallStrong : type.bodyStrong, { color: fg }]}>{label}</Text>
    </Pressable>
  );
}

/** Two or three actions side by side, each taking an equal share. */
export function Actions({ children }: { children: ReactNode }) {
  return <View style={{ flexDirection: "row", gap: 10 }}>{children}</View>;
}

export function Chip({ label, selected = false, onPress, icon }: { label: string; selected?: boolean; onPress?(): void; icon?: IconName }) {
  const { colors } = useTheme();
  const fg = selected ? colors.onChipOn : colors.text2;
  return (
    <Pressable accessibilityRole={onPress ? "button" : undefined} accessibilityLabel={label} accessibilityState={{ selected }} disabled={!onPress} onPress={onPress}
      style={{ flexDirection: "row", alignItems: "center", gap: 5, paddingHorizontal: 13, paddingVertical: 6, borderRadius: 999,
        backgroundColor: selected ? colors.chipOn : colors.chip, borderWidth: 1, borderColor: selected ? colors.text : colors.chipLine }}>
      {icon && <Icon name={icon} size={14} color={fg} />}
      <Text style={[type.small, { color: fg, fontWeight: selected ? "600" : "400" }]}>{label}</Text>
    </Pressable>
  );
}

export type Tone = "run" | "warn" | "muted" | "danger" | "ok";
export function Tag({ label, tone = "muted", dot = false }: { label: string; tone?: Tone; dot?: boolean }) {
  const { colors } = useTheme();
  const [bg, fg] = tone === "run" ? [colors.successSoft, colors.successText] : tone === "warn" ? [colors.warningSoft, colors.warningText]
    : tone === "danger" ? [colors.dangerSoft, colors.danger] : tone === "ok" ? [colors.successSoft, colors.successText] : [colors.chip, colors.muted];
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 5, paddingHorizontal: 8, paddingVertical: 2, borderRadius: 999, backgroundColor: bg }}>
      {dot && <View style={{ width: 6, height: 6, borderRadius: 3, backgroundColor: fg }} />}
      <Text style={[type.caption, { color: fg, fontWeight: "600" }]}>{label}</Text>
    </View>
  );
}

export function Card({ children, style, tone = "plain" }: { children: ReactNode; style?: StyleProp<ViewStyle>; tone?: "plain" | "warn" | "focus" }) {
  const { colors, radius } = useTheme();
  const look = tone === "warn" ? { backgroundColor: colors.warningSoft, borderColor: colors.warningLine }
    : tone === "focus" ? { backgroundColor: colors.card, borderColor: colors.text2 } : { backgroundColor: colors.card, borderColor: colors.line };
  return <View style={[{ borderRadius: radius.lg, borderWidth: 1, padding: 14, gap: 10 }, look, style]}>{children}</View>;
}

/** A message across the screen: what happened, and the one thing to do about it. */
export function Banner({ tone = "neutral", icon, title, body, action, secondary, onDismiss, dismissLabel }: {
  tone?: "neutral" | "warn" | "danger"; icon?: IconName; title: string; body?: string;
  action?: { label: string; onPress(): void; disabled?: boolean; accessibilityLabel?: string };
  secondary?: { label: string; onPress(): void; disabled?: boolean; accessibilityLabel?: string };
  onDismiss?(): void; dismissLabel?: string;
}) {
  const { colors, radius } = useTheme();
  const [bg, fg, line] = tone === "warn" ? [colors.warningSoft, colors.warningText, colors.warningLine]
    : tone === "danger" ? [colors.dangerSoft, colors.danger, colors.dangerSoft] : [colors.card, colors.text2, colors.line];
  return (
    <View accessibilityRole={tone === "neutral" ? undefined : "alert"} style={{ flexDirection: "row", gap: 10, padding: 12, borderRadius: radius.md, backgroundColor: bg, borderWidth: 1, borderColor: line }}>
      {icon && <View style={{ paddingTop: 1 }}><Icon name={icon} size={18} color={fg} /></View>}
      <View style={{ flex: 1, gap: 6 }}>
        <View style={{ gap: 2 }}>
          <Text style={[type.smallStrong, { color: tone === "neutral" ? colors.text : fg }]}>{title}</Text>
          {!!body && <Text style={[type.small, { color: tone === "neutral" ? colors.text2 : fg, opacity: tone === "neutral" ? 1 : 0.9 }]}>{body}</Text>}
        </View>
        {(action || secondary) && <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
          {action && <Button small variant="secondary" label={action.label} accessibilityLabel={action.accessibilityLabel} onPress={action.onPress} disabled={action.disabled} />}
          {secondary && <Button small variant="text" label={secondary.label} accessibilityLabel={secondary.accessibilityLabel} onPress={secondary.onPress} disabled={secondary.disabled} />}
        </View>}
      </View>
      {onDismiss && <IconButton icon="x" size={28} label={dismissLabel ?? "Dismiss"} onPress={onDismiss} />}
    </View>
  );
}

export function SectionLabel({ children }: { children: ReactNode }) {
  return <T variant="label" tone="muted" style={{ paddingHorizontal: 6, paddingTop: 14, paddingBottom: 6 }}>{children}</T>;
}

export function Group({ children }: { children: ReactNode }) {
  const { colors, radius } = useTheme();
  return <View style={{ borderRadius: radius.lg, backgroundColor: colors.card, borderWidth: 1, borderColor: colors.line, overflow: "hidden" }}>{children}</View>;
}

export function Row({ icon, lead, title, subtitle, subtitleLines = 2, right, onPress, danger = false, inset = false, first = false, accessibilityLabel, disabled = false }: {
  icon?: IconName; title: string; subtitle?: string; right?: ReactNode; onPress?(): void; danger?: boolean; inset?: boolean; first?: boolean;
  /** In the icon's place: an Agent's own mark. */
  lead?: ReactNode; subtitleLines?: number;
  accessibilityLabel?: string; disabled?: boolean;
}) {
  const { colors } = useTheme();
  const tint = danger ? colors.danger : colors.text2;
  const body = (
    <>
      {lead ?? (icon && <Icon name={icon} size={20} color={tint} />)}
      <View style={{ flex: 1, gap: 1, minWidth: 0 }}>
        <Text style={[type.body, { color: danger ? colors.danger : colors.text, fontWeight: "500" }]}>{title}</Text>
        {!!subtitle && <Text numberOfLines={subtitleLines} style={[type.small, { color: colors.muted }]}>{subtitle}</Text>}
      </View>
      {right}
    </>
  );
  const style = { flexDirection: "row" as const, alignItems: "center" as const, gap: 14, minHeight: 54, paddingVertical: 10, paddingRight: 14,
    paddingLeft: inset ? 48 : 14, borderTopWidth: first ? 0 : 1, borderTopColor: colors.line, opacity: disabled ? 0.45 : 1 };
  return onPress
    ? <Pressable accessibilityRole="button" accessibilityLabel={accessibilityLabel ?? title} accessibilityState={{ disabled }} disabled={disabled} onPress={onPress}
      style={({ pressed }) => [style, pressed && { backgroundColor: colors.raised }]}>{body}</Pressable>
    : <View style={style}>{body}</View>;
}

export function Switch({ value, onChange, label, disabled = false }: { value: boolean; onChange(value: boolean): void; label: string; disabled?: boolean }) {
  const { colors, dark } = useTheme();
  return <NativeSwitch accessibilityLabel={label} value={value} onValueChange={onChange} disabled={disabled}
    trackColor={{ false: colors.lineStrong, true: colors.primary }} thumbColor={value ? (dark ? colors.onPrimary : colors.card) : dark ? colors.muted : colors.card}
    ios_backgroundColor={colors.lineStrong} />;
}

export function Segmented<V extends string>({ options, value, onChange, label }: {
  options: Array<{ value: V; label: string }>; value: V; onChange(value: V): void; label: string;
}) {
  const { colors } = useTheme();
  return (
    <View accessibilityLabel={label} style={{ flexDirection: "row", padding: 3, borderRadius: 999, backgroundColor: colors.chip, gap: 2 }}>
      {options.map((option) => {
        const on = option.value === value;
        return (
          <Pressable key={option.value} accessibilityRole="radio" accessibilityLabel={option.label} accessibilityState={{ checked: on }} onPress={() => onChange(option.value)}
            style={{ paddingHorizontal: 11, paddingVertical: 5, borderRadius: 999, backgroundColor: on ? colors.chipOn : "transparent" }}>
            <Text style={[type.small, { color: on ? colors.onChipOn : colors.text2, fontWeight: on ? "600" : "400" }]}>{option.label}</Text>
          </Pressable>
        );
      })}
    </View>
  );
}

/** A choice among a few labelled options, one per line. */
export function RadioList<V extends string>({ options, value, onChange, disabled = false, label }: {
  options: Array<{ value: V; label: string; detail?: string }>; value: V | undefined; onChange(value: V): void; disabled?: boolean; label?: string;
}) {
  const { colors, radius } = useTheme();
  return (
    <View accessibilityLabel={label} style={{ gap: 8 }}>
      {options.map((option) => {
        const on = option.value === value;
        return (
          <Pressable key={option.value} accessibilityRole="radio" accessibilityLabel={option.label} accessibilityState={{ checked: on, disabled }} disabled={disabled}
            onPress={() => onChange(option.value)}
            style={{ flexDirection: "row", alignItems: "center", gap: 12, paddingVertical: 11, paddingHorizontal: 12, borderRadius: radius.md,
              borderWidth: 1, borderColor: on ? colors.text : colors.line, backgroundColor: on ? colors.raised : colors.card, opacity: disabled ? 0.5 : 1 }}>
            <View style={{ width: 18, height: 18, borderRadius: 9, borderWidth: on ? 5 : 2, borderColor: on ? colors.text : colors.muted }} />
            <View style={{ flex: 1, gap: 1 }}>
              <Text style={[type.body, { color: colors.text }]}>{option.label}</Text>
              {!!option.detail && <Text style={[type.small, { color: colors.muted }]}>{option.detail}</Text>}
            </View>
          </Pressable>
        );
      })}
    </View>
  );
}

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <View style={{ gap: 6 }}>
      <T variant="label" tone="text2">{label}</T>
      {children}
      {!!hint && <T variant="small" tone="muted">{hint}</T>}
    </View>
  );
}

export function Input({ style, ...props }: TextInputProps) {
  const { colors, radius } = useTheme();
  return <TextInput placeholderTextColor={colors.muted} {...props}
    style={[{ minHeight: 46, paddingHorizontal: 12, paddingVertical: 10, borderRadius: radius.md, borderWidth: 1, borderColor: colors.inputLine,
      backgroundColor: colors.input, color: colors.text, fontSize: 16, textAlignVertical: props.multiline ? "top" : "center" }, style]} />;
}

export function Spinner({ label, size = "small" }: { label: string; size?: "small" | "large" }) {
  const { colors } = useTheme();
  return <ActivityIndicator accessibilityLabel={label} size={size} color={colors.muted} />;
}

export function Empty({ icon, title, body, children }: { icon: IconName; title: string; body?: string; children?: ReactNode }) {
  const { colors } = useTheme();
  return (
    <View style={{ alignItems: "center", paddingVertical: 48, paddingHorizontal: 24, gap: 10 }}>
      <View style={{ width: 52, height: 52, borderRadius: 26, backgroundColor: colors.raised, alignItems: "center", justifyContent: "center" }}>
        <Icon name={icon} size={24} color={colors.muted} />
      </View>
      <T variant="bodyStrong" style={{ textAlign: "center" }}>{title}</T>
      {!!body && <T variant="small" tone="muted" style={{ textAlign: "center" }}>{body}</T>}
      {children}
    </View>
  );
}

/**
 * A sheet's contents that fail to draw say so in the sheet, which still
 * closes, where the failure would close the app (the allowance sheet asked
 * Hermes for what it lacks).
 */
class Drawn extends Component<{ children: ReactNode; failed(reason: string): string }, { reason?: string }> {
  state: { reason?: string } = {};
  static getDerivedStateFromError(error: unknown) { return { reason: error instanceof Error ? error.message : String(error) }; }
  render() { return this.state.reason === undefined ? this.props.children : <T variant="small" tone="danger" selectable>{this.props.failed(this.state.reason)}</T>; }
}

/** A sheet from the bottom edge, for a task that belongs to the screen beneath. */
export function Sheet({ visible, title, onClose, closeLabel, children, footer, full = false, leading, subtitle }: {
  visible: boolean; title: string; onClose(): void; closeLabel: string; children: ReactNode; footer?: ReactNode; full?: boolean;
  /** A control at the head's start (a back arrow); the title is then centred, as Claude's phone app heads its step sheets. */
  leading?: ReactNode; subtitle?: string;
}) {
  const { colors } = useTheme();
  const insets = useSafeAreaInsets();
  const styles = useSheetStyles();
  const strings = useStrings();
  return (
    <Modal visible={visible} transparent animationType="slide" statusBarTranslucent navigationBarTranslucent onRequestClose={onClose}>
      <View style={styles.backdrop}>
        <Pressable accessibilityLabel={closeLabel} style={{ flex: 1 }} onPress={onClose} />
        <View style={[styles.sheet, { paddingBottom: Math.max(insets.bottom, 12), maxHeight: full ? "94%" : "86%" }, full && { height: "94%" }]}>
          <View style={styles.grip} />
          {leading ? (
            <View style={[styles.head, { paddingLeft: 8 }]}>
              <View style={{ width: 36 }}>{leading}</View>
              <View style={{ flex: 1, alignItems: "center" }}>
                <T variant="title" lines={1}>{title}</T>
                {!!subtitle && <T variant="caption" tone="muted">{subtitle}</T>}
              </View>
              <View style={{ width: 36 }} />
            </View>
          ) : (
            <View style={styles.head}>
              <T variant="title" style={{ flex: 1 }}>{title}</T>
              <IconButton icon="x" label={closeLabel} onPress={onClose} size={36} />
            </View>
          )}
          <ScrollView style={{ flexGrow: 0, flexShrink: 1 }} contentContainerStyle={{ paddingHorizontal: 16, paddingBottom: 12, gap: 12 }} keyboardShouldPersistTaps="handled">
            <Drawn key={String(visible)} failed={strings.common.cannotShow}>{children}</Drawn>
          </ScrollView>
          {footer && <View style={{ paddingHorizontal: 16, paddingTop: 10, gap: 8, borderTopWidth: 1, borderTopColor: colors.line }}>{footer}</View>}
        </View>
      </View>
    </Modal>
  );
}
const useSheetStyles = makeStyles(({ colors }) => ({
  backdrop: { flex: 1, backgroundColor: colors.scrim, justifyContent: "flex-end" },
  sheet: { backgroundColor: colors.bg, borderTopLeftRadius: 22, borderTopRightRadius: 22, paddingTop: 8 },
  grip: { alignSelf: "center", width: 36, height: 4, borderRadius: 2, backgroundColor: colors.lineStrong, marginBottom: 6 },
  head: { flexDirection: "row", alignItems: "center", paddingLeft: 18, paddingRight: 8, paddingBottom: 6 },
}));

/** A confirmation: what will happen, and the button that does it. */
export function Confirm({ visible, title, body, confirmLabel, cancelLabel, onConfirm, onCancel, danger = false, busy = false, disabled = false }: {
  visible: boolean; title: string; body: string; confirmLabel: string; cancelLabel: string; onConfirm(): void; onCancel(): void; danger?: boolean; busy?: boolean; disabled?: boolean;
}) {
  const { colors, radius } = useTheme();
  return (
    <Modal visible={visible} transparent animationType="fade" statusBarTranslucent onRequestClose={onCancel}>
      <View style={{ flex: 1, backgroundColor: colors.scrim, justifyContent: "center", padding: 28 }}>
        <View accessibilityRole="alert" style={{ backgroundColor: colors.card, borderRadius: radius.lg + 4, padding: 20, gap: 14 }}>
          <T variant="title">{title}</T>
          <T tone="text2">{body}</T>
          <Actions>
            <Button grow label={cancelLabel} onPress={onCancel} disabled={busy} />
            <Button grow variant={danger ? "danger" : "primary"} label={confirmLabel} onPress={onConfirm} disabled={busy || disabled} busy={busy} />
          </Actions>
        </View>
      </View>
    </Modal>
  );
}
