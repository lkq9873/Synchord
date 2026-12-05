import { useEffect, useState } from "react";
import { Pressable, Text, View } from "react-native";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import type { AgentKind } from "../../../desktop/src/generated/AgentKind";
import type { SessionLaunchOptions } from "../../../desktop/src/generated/SessionLaunchOptions";
import { toolLimitCount, toolLimitWords } from "../../../desktop/src/ToolLimitsDialog";
import { Icon, type IconName } from "./icons";
import { Sheet, T } from "./kit";
import { useStrings, useText } from "./strings";
import { type, useTheme } from "./theme";

/**
 * What a conversation was started with and keeps (`session.launchOptions`):
 * read once it is open and the desktop is there. A desktop that cannot say
 * (an older one, a record it cannot read) leaves nothing said rather than
 * saying none were chosen, as on the desktop (`launchOptions.ts`).
 */
export function useLaunchOptions(client: PhoneConnection, sessionId: string, active: boolean): SessionLaunchOptions | undefined {
  const [read, setRead] = useState<{ sessionId: string; options: SessionLaunchOptions }>();
  useEffect(() => {
    if (!active) return;
    let live = true;
    (async () => client.results(sessionId).launchOptions())()
      .then((options) => { if (live) setRead({ sessionId, options }); }, () => undefined);
    return () => { live = false; };
  }, [client, sessionId, active]);
  return read?.sessionId === sessionId ? read.options : undefined;
}

/** One of the conversation's chips above its message box, as the model's. */
export function Chip({ icon, label, onPress, disabled = false }: { icon: IconName; label: string; onPress(): void; disabled?: boolean }) {
  const { colors } = useTheme();
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={disabled} onPress={onPress}
      style={{ flexDirection: "row", alignItems: "center", gap: 4, paddingHorizontal: 10, paddingVertical: 5, borderRadius: 999, maxWidth: "100%",
        backgroundColor: colors.chip, borderWidth: 1, borderColor: colors.chipLine, opacity: disabled ? 0.5 : 1 }}>
      <Icon name={icon} size={13} color={colors.text2} />
      <Text numberOfLines={1} style={[type.caption, { color: colors.text2, flexShrink: 1 }]}>{label}</Text>
    </Pressable>
  );
}

/**
 * The start choices a conversation carries, said as the desktop says them
 * beside its title (e18ec1eb): "Appended prompt" and "N tools limited",
 * each opening a sheet with the words or the tools, where the desktop shows
 * them on hover.
 */
export function StartChoiceChips({ agent, options }: { agent: AgentKind; options: SessionLaunchOptions | undefined }) {
  const strings = useStrings(), text = useText(), { colors, radius } = useTheme();
  const [open, setOpen] = useState<"prompt" | "tools">();
  const prompt = options?.appendSystemPrompt?.trim();
  const count = toolLimitCount(agent, options?.toolRestrictions);
  const words = toolLimitWords(agent, options?.toolRestrictions, text.toolLimits);
  return (
    <>
      {!!prompt && <Chip icon="plan" label={text.workbench.appendPromptCarried} onPress={() => setOpen("prompt")} />}
      {count > 0 && <Chip icon="wrench" label={text.toolLimits.chosen(count)} onPress={() => setOpen("tools")} />}
      <Sheet visible={open !== undefined} title={open === "prompt" ? text.workbench.appendPromptCarried : text.toolLimits.chosen(count)}
        onClose={() => setOpen(undefined)} closeLabel={strings.common.close}>
        {open === "prompt" && !!prompt && <View style={{ gap: 10 }}>
          <T variant="small" tone="muted">{text.workbench.appendPromptCarriedAbout}</T>
          <View style={{ borderRadius: radius.md, backgroundColor: colors.raised, padding: 14 }}><T selectable>{prompt}</T></View>
        </View>}
        {open === "tools" && <View style={{ gap: 10 }}>
          <T variant="small" tone="muted">{text.toolLimits.carriedAbout}</T>
          {words.map((line, index) => <View key={index} style={{ flexDirection: "row", gap: 8 }}>
            <T tone="muted">•</T><T style={{ flex: 1 }} selectable>{line}</T>
          </View>)}
        </View>}
      </Sheet>
    </>
  );
}
