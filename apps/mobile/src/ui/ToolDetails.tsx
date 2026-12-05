import { Linking, ScrollView, Text, View } from "react-native";
import type { GitOperation } from "../../../desktop/src/generated/GitOperation";
import type { ToolDetail } from "../../../desktop/src/generated/ToolDetail";
import type { ToolText } from "../../../desktop/src/generated/ToolText";
import { displayCommand } from "../../../desktop/src/shellDisplay";
import { formatAttachmentSize } from "../../../desktop/src/attachments";
import { T, Tag } from "./kit";
import { Markdown } from "./markdown";
import { RecordedImages, type RecordedScope } from "./RecordedMedia";
import { Note } from "./shell";
import { useText } from "./strings";
import { useTheme } from "./theme";

/** Monospace text the Agent recorded, scrolling sideways rather than wrapping. */
export function CodeText({ text, diff = false, maxHeight = 320 }: { text: string; diff?: boolean; maxHeight?: number }) {
  const { colors, radius, font } = useTheme();
  const lines = diff ? text.split("\n") : undefined;
  const lineColor = (line: string) => line.startsWith("+") && !line.startsWith("+++") ? colors.successText
    : line.startsWith("-") && !line.startsWith("---") ? colors.danger : line.startsWith("@@") ? colors.muted : colors.onCode;
  return (
    <ScrollView nestedScrollEnabled style={{ maxHeight, borderRadius: radius.md, backgroundColor: colors.code, borderWidth: 1, borderColor: colors.line }}>
      <ScrollView horizontal nestedScrollEnabled showsHorizontalScrollIndicator={false} contentContainerStyle={{ padding: 10 }}>
        <Text selectable style={{ fontFamily: font.mono, fontSize: 12.5, lineHeight: 18, color: colors.onCode }}>
          {lines ? lines.map((line, index) => <Text key={index} style={{ color: lineColor(line) }}>{index ? "\n" : ""}{line}</Text>) : text}
        </Text>
      </ScrollView>
    </ScrollView>
  );
}

function Recorded({ value, label, diff }: { value?: ToolText; label?: string; diff?: boolean }) {
  const text = useText().timeline;
  if (!value) return null;
  return (
    <View style={{ gap: 6 }}>
      {!!label && <T variant="label" tone="text2">{label}</T>}
      <CodeText text={value.text} diff={diff} />
      {value.omittedBytes !== undefined && <Note>{text.omitted(formatAttachmentSize(value.omittedBytes))}</Note>}
    </View>
  );
}

/**
 * What a command did in Git, as the Agent reported it (the desktop's
 * `GitOperationNote`): reported facts, not a reading of the output. A pull
 * request's address opens only when it is an https one.
 */
export function GitOperationNote({ operation }: { operation: GitOperation }) {
  const text = useText().timeline.gitOperation, { colors } = useTheme();
  const parts: string[] = [];
  if (operation.commit) parts.push(`${text.commit[operation.commit.kind]} ${operation.commit.sha.slice(0, 12)}${operation.commit.branch ? ` ${text.onBranch(operation.commit.branch)}` : ""}`);
  if (operation.push) parts.push(text.pushed(operation.push.branch));
  if (operation.branch) parts.push(`${text.branch[operation.branch.action]} ${operation.branch.ref}`);
  const request = operation.pullRequest, url = request?.url && /^https:\/\//.test(request.url) ? request.url : undefined;
  if (parts.length === 0 && !request) return null;
  return (
    <Note icon="link">
      {["Git", ...parts].join(" · ")}
      {request && <Text accessibilityRole={url ? "link" : undefined} onPress={url ? () => { void Linking.openURL(url).catch(() => undefined); } : undefined}
        style={url ? { color: colors.text, textDecorationLine: "underline" } : undefined}>{` · ${text.pullRequest(request.number, text.pullRequestAction[request.action])}`}</Text>}
    </Note>
  );
}

/** The actual evidence of a tool call or an approval, without vendor formatting. */
export function ToolDetails({ detail, scope }: { detail: ToolDetail; scope?: RecordedScope }) {
  const text = useText();
  const images = scope && (detail.type === "mcp" || detail.type === "text" || detail.type === "generated_media") && detail.images?.length
    ? <RecordedImages images={detail.images} scope={scope} /> : null;
  switch (detail.type) {
    case "command":
      return (
        <View style={{ gap: 8 }}>
          <CodeText text={`$ ${displayCommand(detail.command)}`} />
          {!!detail.cwd && <Note icon="folder">{detail.cwd}</Note>}
          <Recorded value={detail.output} />
          {detail.exit_code !== undefined && <Note>{text.timeline.exitCode(detail.exit_code)}</Note>}
          {detail.gitOperation && <GitOperationNote operation={detail.gitOperation} />}
        </View>
      );
    case "file_changes":
      return (
        <View style={{ gap: 10 }}>
          {detail.changes.map((change, index) => (
            <View key={index} style={{ gap: 6 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <Tag label={text.timeline.change[change.change]} tone={change.change === "deleted" ? "danger" : change.change === "added" ? "ok" : "muted"} />
                <T variant="smallStrong" selectable style={{ flexShrink: 1 }}>{change.path}{change.movePath ? ` → ${change.movePath}` : ""}</T>
              </View>
              {change.diff ? <Recorded value={change.diff} diff /> : <Note>{text.timeline.noDiff}</Note>}
            </View>
          ))}
        </View>
      );
    case "mcp":
      return (
        <View style={{ gap: 8 }}>
          <T variant="smallStrong">{detail.server} · {detail.tool}</T>
          <Recorded value={detail.arguments} label={text.timeline.arguments} />
          <Recorded value={detail.result} label={text.timeline.result} />
          {!!detail.error && <Note icon="alert" tone="danger">{detail.error}</Note>}
          {images}
        </View>
      );
    case "text":
      return <View style={{ gap: 8 }}><Recorded value={detail.input} /><Recorded value={detail.output} />{images}</View>;
    case "artifact":
      return (
        <View style={{ gap: 8 }}>
          <T variant="bodyStrong">{detail.name}</T>
          {!!detail.summary && <T tone="text2" selectable>{detail.summary}</T>}
          {!!detail.path && <Note icon="file">{detail.path}</Note>}
          {detail.content && <Markdown text={detail.content.text} />}
          {detail.content?.omittedBytes !== undefined && <Note>{text.timeline.documentCut}</Note>}
        </View>
      );
    case "generated_media":
      return (
        <View style={{ gap: 8 }}>
          {!!detail.prompt && <T tone="text2" selectable>{detail.prompt}</T>}
          {!!detail.path && <Note icon="file">{detail.path}</Note>}
          <Note icon="image">{detail.media === "video" ? text.timeline.generatedVideo : text.timeline.generatedImage}</Note>
          {images}
        </View>
      );
    case "auto_review":
      return (
        <View style={{ gap: 8 }}>
          <CodeText text={detail.action} />
          {detail.outcome && <Note icon="shield">{[text.autoReview.outcome[detail.outcome], detail.risk ? text.autoReview.risk[detail.risk] : ""].filter(Boolean).join(" · ")}</Note>}
          {!!detail.rationale && <T tone="text2" selectable>{detail.rationale}</T>}
        </View>
      );
  }
}
