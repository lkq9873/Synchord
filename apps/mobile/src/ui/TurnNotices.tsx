import { createContext, useContext, useState } from "react";
import { Pressable, Text, View } from "react-native";
import type { ActionableAgentError, AgentIssue } from "../../../desktop/src/agentErrors";
import type { TurnRetry } from "../../../desktop/src/sessionHydration";
import { Icon } from "./icons";
import { Button, T } from "./kit";
import { useStrings, useText } from "./strings";
import { type, useTheme } from "./theme";

/**
 * What the phone can do about a failed turn where it is: open its own
 * sign-in (Settings → accounts, the desktop's "Sign in / switch account" run
 * on the computer) and the conversation's allowance sheet. Unset, the phone
 * has no such way (an older desktop, or a picture without the workbench).
 */
export type TurnErrorWays = { signIn?(): void; allowance?(): void };
export const TurnErrorActions = createContext<TurnErrorWays>({});

/**
 * Issues whose advice is the desktop's to follow: rescanning, health,
 * diagnostics, the Agent's own settings or desktop app, a project's folder.
 * The phone says so rather than leaving a step it has no control for. The
 * rest are waiting, trying again or choosing another model or conversation,
 * which the phone does; sign-in and allowances have their own way here.
 */
const ON_COMPUTER: ReadonlySet<AgentIssue> = new Set<AgentIssue>([
  "modelUnavailable", "policyDenied", "workspaceConflict", "workspaceUnavailable", "museWslTrust", "codexStateUpdating",
  "operationTimedOut", "protocolFailed", "processExited", "unknownFailure",
]);

/**
 * A failed turn as the desktop's `AgentErrorNotice` says it: the condition
 * `classifyAgentError` named, what to do about it, and the Agent's own words
 * folded under "Native detail". The desktop's one button, Agent health, is a
 * page the phone does not have: a sign-in opens the phone's own, an allowance
 * the conversation's allowance sheet, and what only the computer does is
 * said to be done there.
 */
export function AgentErrorNote({ error, message, afterReply }: { error: ActionableAgentError; message: string; afterReply: boolean }) {
  const text = useText(), copy = text.agentErrors, strings = useStrings(), { colors, radius, font } = useTheme();
  const ways = useContext(TurnErrorActions);
  const [detail, setDetail] = useState(false);
  const issue = copy[error.issue];
  const way = error.kind === "authentication" && ways.signIn ? { label: strings.accounts.signIn, onPress: ways.signIn }
    : error.kind === "quota" && ways.allowance ? { label: strings.usage.ring, onPress: ways.allowance } : undefined;
  const elsewhere = !way && (ON_COMPUTER.has(error.issue) || error.kind === "authentication");
  // The desktop's words for Antigravity's sign-in point at its Usage page; here the button under them is the way.
  const action = error.issue === "antigravitySignInRequired" && way ? strings.chat.antigravitySignIn : issue.action;
  return (
    <View accessibilityRole="alert" style={{ gap: 6, padding: 12, borderRadius: radius.md, backgroundColor: colors.dangerSoft }}>
      <View style={{ flexDirection: "row", gap: 8, alignItems: "flex-start" }}>
        <View style={{ paddingTop: 1 }}><Icon name="alert" size={16} color={colors.danger} /></View>
        <T variant="smallStrong" tone="danger" style={{ flex: 1 }}>{issue.title}</T>
      </View>
      <T variant="small" tone="text2">{afterReply ? `${copy.afterReply} ${action}` : action}</T>
      {elsewhere && <T variant="caption" tone="muted">{strings.chat.onComputer}</T>}
      <View style={{ flexDirection: "row", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
        {way && <Button small label={way.label} onPress={way.onPress} />}
        <Pressable accessibilityRole="button" accessibilityState={{ expanded: detail }} accessibilityLabel={copy.nativeDetail} onPress={() => setDetail(!detail)} hitSlop={6}
          style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 4, paddingVertical: 6 }, pressed && { opacity: 0.6 }]}>
          <T variant="caption" tone="muted">{copy.nativeDetail}</T>
          <Icon name={detail ? "chevronDown" : "chevronRight"} size={12} color={colors.muted} />
        </Pressable>
      </View>
      {detail && <View style={{ padding: 8, borderRadius: radius.sm, backgroundColor: colors.sunken }}>
        <Text selectable style={{ fontFamily: font.mono, fontSize: 12, lineHeight: 17, color: colors.text2 }}>{message}</Text>
      </View>}
    </View>
  );
}

/**
 * A turn waiting on the Agent's own scheduled retry (the desktop's
 * `TurnRetryNotice`): which attempt comes next and the wait the Agent set,
 * with no countdown it did not give; the reason as it wrote it.
 */
export function TurnRetryNote({ retry }: { retry: TurnRetry }) {
  const text = useText().turnRetry, { colors, radius } = useTheme();
  return (
    <View accessibilityRole="text" accessibilityLiveRegion="polite"
      style={{ gap: 4, padding: 12, borderRadius: radius.md, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.card }}>
      <View style={{ flexDirection: "row", gap: 8, alignItems: "center" }}>
        <Icon name="clock" size={15} color={colors.text2} />
        <T variant="smallStrong" style={{ flex: 1 }}>{text.title}</T>
      </View>
      <T variant="caption" tone="text2">{text.detail(retry.next_attempt, retry.max_attempts, Math.ceil(retry.delay_ms / 1000))}</T>
      <Text selectable style={[type.small, { color: colors.text }]}>{retry.reason}</Text>
      <T variant="caption" tone="muted">{text.note}</T>
    </View>
  );
}
