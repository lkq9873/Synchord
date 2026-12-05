import { useEffect, useState } from "react";
import { Pressable, View } from "react-native";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import { subagentPreviewReason } from "../../../desktop/src/agentdText";
import type { ListSubagentsResponse } from "../../../desktop/src/generated/ListSubagentsResponse";
import type { ReadSubagentResponse } from "../../../desktop/src/generated/ReadSubagentResponse";
import type { SubagentItem } from "../../../desktop/src/generated/SubagentItem";
import type { SubagentSummary } from "../../../desktop/src/generated/SubagentSummary";
import { Icon } from "./icons";
import { Button, Sheet, T, Tag } from "./kit";
import { Markdown } from "./markdown";
import { Note } from "./shell";
import { useLocale, useStrings, useText } from "./strings";
import { serviceMessage } from "../../../desktop/src/serviceText";
import { CodeText } from "./ToolDetails";
import { useTheme } from "./theme";

/** How often an open view reads again: there is no event for a subagent (as on the desktop). */
const REFRESH_MS = 4000;

/** A subagent's name as the contract ranks it: its path, its name, its id. */
const label = (subagent: SubagentSummary) => subagent.agentPath || subagent.name || subagent.id;

/**
 * A conversation's subagents, and each one's own conversation, as the
 * desktop's Subagents tab shows them: read from the desktop while the sheet is
 * open, read-only. Stopping one, or telling it something, is in Tasks.
 */
export function SubagentsSheet({ client, sessionId, agentName, visible, onClose }: {
  client: PhoneConnection; sessionId: string; agentName: string; visible: boolean; onClose(): void;
}) {
  const strings = useStrings(), text = useText().subagents, locale = useLocale(), { colors } = useTheme();
  const [selected, setSelected] = useState<string>();
  const [list, setList] = useState<ListSubagentsResponse>();
  const [detail, setDetail] = useState<ReadSubagentResponse>();
  const [failure, setFailure] = useState<string>();
  const [attempt, setAttempt] = useState(0);
  useEffect(() => { if (!visible) { setSelected(undefined); setList(undefined); setDetail(undefined); setFailure(undefined); } }, [visible]);
  useEffect(() => {
    if (!visible) return;
    let live = true, timer: ReturnType<typeof setTimeout> | undefined;
    setFailure(undefined);
    const once = () => {
      let read: Promise<void>;
      try {
        const results = client.results(sessionId);
        read = selected ? results.subagent(selected).then((value) => { if (live) setDetail(value); })
          : results.subagents().then((value) => { if (live) setList(value); });
      } catch (cause) { read = Promise.reject(cause); }
      read.then(() => { if (live) timer = setTimeout(once, REFRESH_MS); })
        .catch((cause) => { if (live) setFailure(cause instanceof Error ? serviceMessage(locale, cause.message) : strings.common.readFailed); });
    };
    once();
    return () => { live = false; if (timer) clearTimeout(timer); };
  }, [client, client.generation, sessionId, selected, visible, attempt, strings.common.readFailed, locale]);

  const shown = selected ? detail?.subagent.id === selected ? detail : undefined : undefined;
  const status = (subagent: SubagentSummary) => <Tag label={text.status[subagent.status]} tone={subagent.status === "running" ? "run" : subagent.status === "error" ? "danger" : subagent.status.startsWith("waiting") ? "warn" : "muted"} dot={subagent.status === "running"} />;
  const retry = failure ? <View style={{ flexDirection: "row" }}><Button small icon="refresh" label={text.refresh} onPress={() => setAttempt((value) => value + 1)} /></View> : null;
  return (
    <Sheet visible={visible} title={text.title} onClose={onClose} closeLabel={strings.common.close} full>
      {selected ? <>
        <Pressable accessibilityRole="button" accessibilityLabel={text.all} onPress={() => { setSelected(undefined); setDetail(undefined); setFailure(undefined); }}
          style={{ flexDirection: "row", alignItems: "center", gap: 4, alignSelf: "flex-start", paddingVertical: 4 }}>
          <Icon name="back" size={16} color={colors.text2} /><T variant="small" tone="text2">{text.all}</T>
        </Pressable>
        {shown && <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <T variant="bodyStrong" style={{ flex: 1 }} selectable>{label(shown.subagent)}</T>{status(shown.subagent)}
        </View>}
        <Note icon="info">{shown?.subagent.taskId ? strings.subagents.inTasks : text.readOnly(agentName)}</Note>
        {!!failure && <Note icon="alert" tone="danger">{failure}</Note>}{retry}
        {!shown && !failure && <T variant="small" tone="muted">{text.loading}</T>}
        {shown?.itemsOmitted && <Note>{text.itemsOmitted}</Note>}
        {shown && shown.items.length === 0 && <Note>{text.noItems}</Note>}
        {shown?.items.map((item) => <Item key={item.id} item={item} />)}
      </> : <>
        <Note>{text.intro(agentName)}</Note>
        {!!failure && <Note icon="alert" tone="danger">{failure}</Note>}{retry}
        {!list && !failure && <T variant="small" tone="muted">{text.loading}</T>}
        {list && list.subagents.length === 0 && <Note>{text.empty(agentName)}</Note>}
        {list?.subagents.map((subagent) => (
          <Pressable key={subagent.id} accessibilityRole="button" accessibilityLabel={label(subagent)} onPress={() => setSelected(subagent.id)}
            style={({ pressed }) => ({ gap: 4, padding: 12, borderRadius: 12, borderWidth: 1, borderColor: colors.line, backgroundColor: pressed ? colors.raised : colors.card })}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Icon name="bot" size={16} color={colors.text2} />
              <T variant="bodyStrong" lines={1} style={{ flex: 1 }}>{label(subagent)}</T>
              {status(subagent)}
            </View>
            {!!(subagent.model || subagent.reasoningEffort) && <T variant="caption" tone="muted" lines={1}>{[subagent.model, subagent.reasoningEffort].filter(Boolean).join(" · ")}</T>}
            <T variant="small" tone={subagent.lastMessage ? "text2" : "muted"} lines={2}>{subagent.lastMessage ? subagent.lastMessage.text
              : subagent.lastMessageUnavailableReason ? text.previewUnavailable(subagentPreviewReason(locale, subagent.lastMessageUnavailableReason)) : text.noMessage}</T>
          </Pressable>
        ))}
        {list?.subagentsOmitted && <Note>{text.omitted}</Note>}
      </>}
    </Sheet>
  );
}

/** One entry of a subagent's conversation: what kind, then its words, its reply as Markdown, a tool as code. */
function Item({ item }: { item: SubagentItem }) {
  const text = useText().subagents;
  return (
    <View style={{ gap: 4 }}>
      <T variant="caption" tone="muted">{text.kind[item.kind]}</T>
      {item.kind === "assistant_message" ? <Markdown text={item.text} /> : item.kind === "tool" ? <CodeText text={item.text} /> : <T selectable>{item.text}</T>}
      {item.contentOmitted && <T variant="caption" tone="muted">{text.contentOmitted}</T>}
    </View>
  );
}
