import { useEffect, useState } from "react";
import { Pressable, View } from "react-native";
import Svg, { Circle } from "react-native-svg";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import type { AgentQuotaWindow } from "../../../desktop/src/generated/AgentQuotaWindow";
import type { SessionQuota } from "../../../desktop/src/generated/SessionQuota";
import { quotaWindowLabel } from "../../../desktop/src/agentdText";
import { formatTokens, type ContextReading } from "../../../desktop/src/contextUsage";
import { allowanceTone, parseResetTime, quotaUsedPercent, resetIn } from "../../../desktop/src/quotaReadings";
import { Icon } from "./icons";
import { clockWords, relativeWords } from "./time";
import { Button, Sheet, T } from "./kit";
import { useLocale, useStrings, useText } from "./strings";
import { useTheme } from "./theme";

/**
 * The conversation's context and allowance at the head's end, as Claude's
 * phone app has one ring there (one, as Claude's own, and the context's). The ring is the context window's
 * fill, as the desktop's; an Agent that reports no window shows the desktop's
 * gauge instead. A tap opens what the desktop's context control says: the
 * window, and the plan's windows used, with when each resets.
 */
export function UsageRing({ reading, label, onPress }: { reading?: ContextReading; label: string; onPress(): void }) {
  const { colors } = useTheme();
  const fraction = reading?.fraction ?? 0;
  const tone = fraction >= 0.9 ? colors.danger : fraction >= 0.75 ? colors.warning : colors.text2;
  const size = 22, stroke = 2.4, radius = (size - stroke) / 2, circumference = 2 * Math.PI * radius;
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={label} onPress={onPress} hitSlop={8}
      style={({ pressed }) => [{ width: 40, height: 40, alignItems: "center", justifyContent: "center" }, pressed && { opacity: 0.6 }]}>
      {!reading ? <Icon name="gauge" size={20} color={colors.text2} /> : <Svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} style={{ transform: [{ rotate: "-90deg" }] }}>
        <Circle cx={size / 2} cy={size / 2} r={radius} stroke={colors.lineStrong} strokeWidth={stroke} fill="none" />
        {fraction > 0 && <Circle cx={size / 2} cy={size / 2} r={radius} stroke={tone} strokeWidth={stroke} fill="none" strokeLinecap="round"
          strokeDasharray={`${circumference * Math.min(1, fraction)} ${circumference}`} />}
      </Svg>}
    </Pressable>
  );
}

/** A bar: the used share of the context, or of an allowance window (amber from 80%, red used up, as the desktop's). */
export function Meter({ used, allowance = false, height = 6 }: { used: number; allowance?: boolean; height?: number }) {
  const { colors, radius } = useTheme();
  const level = allowance ? allowanceTone(used) : used >= 90 ? "danger" : used >= 75 ? "warning" : "neutral";
  const tone = level === "danger" ? colors.danger : level === "warning" ? colors.warning : colors.text2;
  return (
    <View style={{ height, borderRadius: radius.pill, backgroundColor: colors.raised, overflow: "hidden" }}>
      <View style={{ width: `${Math.max(0, Math.min(100, used))}%`, height, borderRadius: radius.pill, backgroundColor: tone }} />
    </View>
  );
}

/** Each window's name, when it resets and its share used over a bar; `limit`: how many (a conversation's four, an account's all). */
export function Windows({ windows, limit = 4 }: { windows: readonly AgentQuotaWindow[]; limit?: number }) {
  const copy = useText().contextPanel, locale = useLocale();
  const relative = relativeWords(locale);
  return (
    <View style={{ gap: 14 }}>
      {windows.slice(0, limit).map((window, index) => {
        const used = quotaUsedPercent(window);
        const reset = parseResetTime(window.resetsAt);
        const since = used === undefined && reset !== undefined && reset <= Date.now();
        return (
          <View key={`${window.label}-${index}`} style={{ gap: 6 }}>
            <View style={{ flexDirection: "row", alignItems: "baseline", gap: 8 }}>
              <T style={{ flex: 1 }}>{quotaWindowLabel(locale, window.label)}</T>
              {reset !== undefined && !since && <T variant="caption" tone="muted">{copy.resets(resetIn(relative, reset))}</T>}
              <T variant="bodyStrong">{since ? copy.resetSince : used === undefined ? copy.unknown : `${used}%`}</T>
            </View>
            {used !== undefined && <Meter used={used} allowance />}
          </View>
        );
      })}
    </View>
  );
}

export function UsageSheet({ client, sessionId, agentName, reading, visible, onClose }: {
  client: PhoneConnection; sessionId: string; agentName: string; reading?: ContextReading; visible: boolean; onClose(): void;
}) {
  const strings = useStrings(), copy = useText().contextPanel, locale = useLocale(), { colors, radius } = useTheme();
  const supported = client.snapshot().features?.includes("quota") ?? false;
  const [quota, setQuota] = useState<SessionQuota | null | undefined>(() => client.conversations.quota(sessionId));
  const [reading_, setReading] = useState(false);
  const [failed, setFailed] = useState<string>();
  const read = (refresh: boolean) => {
    setReading(true); setFailed(undefined);
    client.conversations.loadQuota(sessionId, refresh).then(setQuota, (cause: unknown) => setFailed(cause instanceof Error ? cause.message : String(cause))).finally(() => setReading(false));
  };
  // Opening is the ask, as the desktop's control asks when it opens.
  useEffect(() => { if (visible && supported) read(false); }, [visible, supported, sessionId]); // eslint-disable-line react-hooks/exhaustive-deps
  const percent = reading ? Math.round(reading.fraction * 100) : undefined;
  const windows = quota?.windows ?? [];
  return (
    <Sheet visible={visible} title={strings.usage.ring} onClose={onClose} closeLabel={strings.common.close}>
      <View style={{ gap: 10, padding: 14, borderRadius: radius.lg, backgroundColor: colors.card, borderWidth: 1, borderColor: colors.line }}>
        <View style={{ flexDirection: "row", alignItems: "baseline", gap: 8 }}>
          <T variant="bodyStrong" style={{ flex: 1 }}>{copy.title}</T>
          <T tone="text2">{reading ? copy.usedOf(formatTokens(reading.used), formatTokens(reading.size), percent ?? 0) : copy.notReported(agentName)}</T>
        </View>
        {reading && <><Meter used={percent ?? 0} /><T variant="caption" tone="muted">{copy.left(formatTokens(Math.max(0, reading.size - reading.used)))}</T></>}
      </View>
      <View style={{ gap: 14, padding: 14, borderRadius: radius.lg, backgroundColor: colors.card, borderWidth: 1, borderColor: colors.line }}>
        <T variant="bodyStrong">{copy.usage(agentName)}</T>
        {!supported ? <T variant="small" tone="muted">{strings.usage.desktopTooOld}</T>
          : windows.length > 0 ? <Windows windows={windows} />
            : <T variant="small" tone="muted">{reading_ || (quota === undefined && !failed) ? copy.reading : copy.notRead}</T>}
        {supported && quota?.readAtMs !== undefined && <T variant="caption" tone="muted">{copy.reportedAt(clockWords(locale, quota.readAtMs))}</T>}
        {!!failed && <T variant="small" tone="danger">{failed}</T>}
        {supported && <View style={{ flexDirection: "row" }}><Button small label={reading_ ? copy.reading : windows.length > 0 ? copy.readAgain : copy.read} onPress={() => read(true)} disabled={reading_} busy={reading_} /></View>}
      </View>
    </Sheet>
  );
}
