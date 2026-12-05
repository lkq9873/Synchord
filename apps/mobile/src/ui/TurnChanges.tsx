import { useMemo, useState } from "react";
import { Pressable, Text, View } from "react-native";
import type { ToolText } from "../../../desktop/src/generated/ToolText";
import { turnFiles, type TurnDiffFile } from "../../../desktop/src/turnDiff";
import { Icon } from "./icons";
import { T } from "./kit";
import { Note } from "./shell";
import { CodeText } from "./ToolDetails";
import { useText } from "./strings";
import { type, useTheme } from "./theme";

function Stat({ added, removed }: { added: number; removed: number }) {
  const { colors } = useTheme();
  return <Text style={type.caption}><Text style={{ color: colors.successText }}>+{added}</Text><Text style={{ color: colors.danger }}> −{removed}</Text></Text>;
}

function ChangedFile({ file, partial }: { file: TurnDiffFile; partial: boolean }) {
  const text = useText().timeline, { colors } = useTheme();
  const [open, setOpen] = useState(false);
  const path = file.path ?? text.rawDiff;
  const moved = file.change === "moved" && file.previousPath ? `${file.previousPath} → ${path}` : path;
  return (
    <View style={{ gap: 6 }}>
      <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} accessibilityLabel={`${moved} · ${text.change[file.change]}`} onPress={() => setOpen(!open)}
        style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 8, paddingVertical: 4 }, pressed && { opacity: 0.7 }]}>
        <Icon name={open ? "chevronDown" : "chevronRight"} size={14} color={colors.muted} />
        <Text numberOfLines={open ? undefined : 1} ellipsizeMode="head" style={[type.small, { flex: 1, color: colors.text2 }]}>{moved}</Text>
        {file.hasHunks && !partial && !file.binary && <Stat added={file.added} removed={file.removed} />}
        <T variant="caption" tone={file.change === "deleted" ? "danger" : "muted"}>{text.change[file.change]}</T>
      </Pressable>
      {open && file.binary && <Note>{text.binaryDiff}</Note>}
      {open && <CodeText text={file.patch} diff />}
    </View>
  );
}

/**
 * What a turn changed, as the Agent reported it, once the turn has ended
 * (the desktop's `TurnChanges`; not while it runs).
 * One line that opens to the files, each opening to its recorded patch.
 */
export function TurnChanges({ diff }: { diff: ToolText }) {
  const text = useText().timeline, { colors, radius } = useTheme();
  const files = useMemo(() => turnFiles(diff.text), [diff.text]);
  const [open, setOpen] = useState(false);
  const partial = !!diff.omittedBytes;
  const complete = !partial && files.every((file) => file.path);
  const stat = complete && files.every((file) => !file.binary) && files.some((file) => file.hasHunks)
    ? files.reduce((sum, file) => ({ added: sum.added + file.added, removed: sum.removed + file.removed }), { added: 0, removed: 0 }) : undefined;
  const count = files.length > 0 && complete ? text.files(files.length) : undefined;
  return (
    <View style={{ borderRadius: radius.md, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.card, overflow: "hidden" }}>
      <Pressable accessibilityRole="button" accessibilityState={{ expanded: open }} accessibilityLabel={[text.turnChanges, count].filter(Boolean).join(" · ")} onPress={() => setOpen(!open)}
        style={({ pressed }) => [{ flexDirection: "row", alignItems: "center", gap: 9, paddingHorizontal: 12, paddingVertical: 10 }, pressed && { backgroundColor: colors.raised }]}>
        <Icon name="pencil" size={16} color={colors.muted} />
        <T variant="smallStrong" style={{ flex: 1 }}>{text.turnChanges}</T>
        {!!count && <T variant="caption" tone="muted">{count}</T>}
        {stat && <Stat {...stat} />}
        <Icon name={open ? "chevronUp" : "chevronDown"} size={15} color={colors.muted} />
      </Pressable>
      {open && (
        <View style={{ paddingHorizontal: 12, paddingBottom: 12, paddingTop: 8, gap: 8, borderTopWidth: 1, borderTopColor: colors.line }}>
          {files.map((file, index) => <ChangedFile key={`${file.path ?? "raw"}:${index}`} file={file} partial={partial} />)}
          <Note>{files.length === 0 ? (partial ? text.partialDiff : text.noRemainingChanges) : partial ? text.partialDiff : text.recordedDiff}</Note>
        </View>
      )}
    </View>
  );
}
