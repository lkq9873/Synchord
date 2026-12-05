import { useMemo, useState, type ReactNode } from "react";
import { FlatList, Pressable, Text, View } from "react-native";
import type { PhoneConnectionView } from "../../../../packages/phone-client/connection";
import type { PhonePending, PhoneSessionSummary } from "../../../desktop/src/phoneContract";
import { AgentAvatar, Icon } from "./icons";
import { Banner, Chip, Empty, IconButton, Input, Tag } from "./kit";
import { ConnectionLine, folderName, LargeHeader } from "./shell";
import { AGENTS, useLocale, useStrings } from "./strings";
import { type, useTheme } from "./theme";
import { whenWords } from "./time";

type Filter = "all" | "running" | "favorites" | "archived";

function SessionRow({ item, onOpen, onManage }: { item: PhoneSessionSummary; onOpen(id: string): void; onManage?(id: string): void }) {
  const strings = useStrings(), locale = useLocale(), { colors, radius } = useTheme();
  const title = item.title || strings.common.untitled;
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={title} onPress={() => onOpen(item.sessionId)} onLongPress={onManage && (() => onManage(item.sessionId))}
      style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 13, paddingHorizontal: 12, paddingVertical: 11, borderRadius: radius.md },
        pressed && { backgroundColor: colors.raised }]}>
      <AgentAvatar agent={item.agent} size={42} />
      <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Text numberOfLines={1} style={[type.bodyStrong, { color: colors.text, flex: 1, fontSize: 16 }]}>{title}</Text>
          <Text style={[type.caption, { color: colors.muted }]}>{whenWords(locale, item.updatedAtUnixMs)}</Text>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 5, minWidth: 0 }}>
            {item.favorite && <Icon name="star" size={12} color={colors.star} />}
            <Text numberOfLines={1} style={[type.small, { color: colors.muted, flexShrink: 1 }]}>{`${AGENTS[item.agent] ?? item.agent} · ${item.projectName ?? folderName(item.workspacePath)}`}</Text>
          </View>
          {item.pending.approvals > 0 && <Tag tone="warn" label={strings.list.approvals(item.pending.approvals)} />}
          {item.pending.inputs > 0 && <Tag tone="warn" label={strings.list.questions(item.pending.inputs)} />}
          {!!item.activeTurnId && !item.pending.approvals && !item.pending.inputs && <Tag tone="run" dot label={strings.list.running} />}
        </View>
      </View>
    </Pressable>
  );
}

export function ChatsScreen({ view, active, host, requests, onOpen, onCreate, onPending, onReconnect, onManage, notices }: {
  view: PhoneConnectionView; active: boolean; host: string; requests: PhonePending[];
  onOpen(id: string): void; onCreate(): void; onPending(): void; onReconnect(): void; notices: ReactNode;
  /** A long press: the conversation's actions (rename, favourite, archive, delete). */
  onManage?(id: string): void;
}) {
  const strings = useStrings(), { colors } = useTheme();
  const [filter, setFilter] = useState<Filter>("all"), [searching, setSearching] = useState(false), [query, setQuery] = useState("");
  const state = view.state, catalog = state?.catalog;
  // Archived conversations are listed only under their own filter, where they can be taken back.
  const sessions = useMemo(() => (catalog?.sessions ?? []).filter((entry) => filter === "archived" ? entry.archived : !entry.archived)
    .sort((a, b) => Number(b.favorite) - Number(a.favorite) || b.updatedAtUnixMs - a.updatedAtUnixMs || a.sessionId.localeCompare(b.sessionId)), [catalog, filter]);
  const needle = query.trim().toLowerCase();
  const shown = sessions.filter((entry) => (filter === "all" || filter === "archived" || (filter === "running" ? !!entry.activeTurnId : entry.favorite))
    && (!needle || (entry.title || "").toLowerCase().includes(needle) || entry.workspacePath.toLowerCase().includes(needle) || (entry.projectName ?? "").toLowerCase().includes(needle)));
  const status = view.status === "open" ? state?.service.connected ? `${strings.connection.connected} · ${host}` : strings.connection.serviceDown
    : view.status === "incompatible" ? strings.connection.incompatible : view.status === "revoked" ? strings.connection.revoked : strings.connection.connecting;
  const approvals = requests.filter((item) => item.kind === "approval").length, questions = requests.length - approvals;
  const header = (
    <View>
      <LargeHeader title={strings.list.title} subtitle={<ConnectionLine ok={active} label={status} />}
        actions={<>
          <IconButton icon="search" label={strings.list.search} onPress={() => { setSearching(!searching); if (searching) setQuery(""); }} />
          <IconButton icon="plus" tone="primary" size={38} label={strings.list.newConversation} disabled={!active || !catalog} onPress={onCreate} />
        </>} />
      {searching && <View style={{ paddingHorizontal: 16, paddingBottom: 8 }}>
        <Input accessibilityLabel={strings.list.search} placeholder={strings.list.searchPlaceholder} value={query} onChangeText={setQuery} autoFocus returnKeyType="search" />
      </View>}
      <View style={{ flexDirection: "row", gap: 8, paddingHorizontal: 16, paddingBottom: 8 }}>
        {([["all", strings.list.all], ["running", strings.list.running], ["favorites", strings.list.favorites],
          ...(catalog?.sessions.some((entry) => entry.archived) ? [["archived", strings.manage.archived]] as const : [])] as const).map(([value, label]) =>
          <Chip key={value} label={label} selected={filter === value} onPress={() => setFilter(value)} />)}
      </View>
      <View style={{ paddingHorizontal: 12, gap: 8, paddingBottom: 6 }}>
        {!view.ready && view.status !== "revoked" && (
          <Banner tone={view.error ? "warn" : "neutral"} icon={view.error ? "wifiOff" : "clock"} title={view.error ?? strings.connection.connecting}
            action={{ label: strings.connection.reconnect, onPress: onReconnect }} />
        )}
        {notices}
        {requests.length > 0 && (
          <Pressable accessibilityRole="button" accessibilityLabel={strings.list.attention(requests.length)} onPress={onPending}
            style={{ flexDirection: "row", alignItems: "center", gap: 12, padding: 12, borderRadius: 12, backgroundColor: colors.warningSoft, borderWidth: 1, borderColor: colors.warningLine }}>
            <Icon name="inbox" size={19} color={colors.warningText} />
            <View style={{ flex: 1 }}>
              <Text style={[type.smallStrong, { color: colors.warningText, fontSize: 14.5 }]}>{strings.list.attention(requests.length)}</Text>
              <Text style={[type.caption, { color: colors.warningText, opacity: 0.85 }]}>{strings.list.attentionDetail(approvals, questions)}</Text>
            </View>
            <Icon name="chevronRight" size={18} color={colors.warningText} />
          </Pressable>
        )}
      </View>
    </View>
  );
  const emptyWords = !view.ready ? { icon: "clock" as const, title: strings.list.waiting } : !catalog ? { icon: "alert" as const, title: strings.list.unavailable }
    : sessions.length ? { icon: "search" as const, title: strings.list.emptyFiltered } : { icon: "chats" as const, title: strings.list.empty, body: strings.list.emptyBody };
  return (
    <FlatList data={shown} keyExtractor={(entry) => entry.sessionId} ListHeaderComponent={header} keyboardShouldPersistTaps="handled"
      contentContainerStyle={{ paddingBottom: 16 }} renderItem={({ item }) => <View style={{ paddingHorizontal: 4 }}><SessionRow item={item} onOpen={onOpen} onManage={onManage} /></View>}
      ListEmptyComponent={<Empty icon={emptyWords.icon} title={emptyWords.title} body={"body" in emptyWords ? emptyWords.body : undefined} />} />
  );
}
