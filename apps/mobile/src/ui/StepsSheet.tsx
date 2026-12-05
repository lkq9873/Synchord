import * as Clipboard from "expo-clipboard";
import { useContext, useEffect, useState, type ReactNode } from "react";
import { ActivityIndicator, Pressable, ScrollView, Text, View } from "react-native";
import type { ToolActivity } from "../../../desktop/src/sessionHydration";
import { commandTokens, type CommandTokenKind } from "../../../desktop/src/commandHighlight";
import { displayCommand } from "../../../desktop/src/shellDisplay";
import { stepWords, verbFor } from "../../../desktop/src/stepWords";
import { thoughtCaption } from "../../../desktop/src/turnWork";
import { formatAttachmentSize } from "../../../desktop/src/attachments";
import { Icon, type IconName } from "./icons";
import { IconButton, Sheet, T } from "./kit";
import { Markdown } from "./markdown";
import { WholeOutput, type RecordedScope } from "./RecordedMedia";
import { Note } from "./shell";
import { GitOperationNote, ToolDetails } from "./ToolDetails";
import { WorkspacePath } from "./workspacePath";
import { useStrings, useText } from "./strings";
import { type, useTheme, type Palette } from "./theme";

/**
 * A run's steps in a sheet from the bottom, as Claude's phone app shows them
 * (with its screenshots): a tap on the run opens the
 * list of what was done, a tap on a step its own page -- what the Agent said
 * of it, the command, the output -- and back returns to the list. The thinking
 * the run began with is the list's first row, read whole on its own page.
 */
export type StepsPage = { kind: "list" } | { kind: "step"; id: string } | { kind: "thought" };

const KIND_ICON: Record<string, IconName> = { execute: "terminal", read: "file", edit: "pencil", search: "search", fetch: "globe", mcp: "wrench", agent: "bot" };

export function StepsSheet({ visible, title, tools, thought, start, scope, readsWholeOutput, onClose }: {
  visible: boolean; title: string; tools: ToolActivity[]; thought?: string; start: StepsPage;
  scope: RecordedScope; readsWholeOutput: boolean; onClose(): void;
}) {
  const strings = useStrings(), uiText = useText(), text = uiText.timeline;
  const [page, setPage] = useState<StepsPage>(start);
  const startKey = start.kind === "step" ? `step:${start.id}` : start.kind;
  useEffect(() => { if (visible) setPage(start); }, [visible, startKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // A page opened from the conversation itself has no list to go back to.
  const list = tools.length > 1 || (tools.length > 0 && thought !== undefined);
  const back = list && page.kind !== "list"
    ? <IconButton icon="back" label={strings.steps.back} onPress={() => setPage({ kind: "list" })} size={36} />
    : <IconButton icon="x" label={strings.common.close} onPress={onClose} size={36} />;
  const tool = page.kind === "step" ? tools.find((candidate) => candidate.id === page.id) : undefined;
  const heading = page.kind === "thought" ? uiText.workbench.thinking
    : tool ? strings.steps.kind[tool.kind ?? "other"] ?? strings.steps.kind.other : title;
  return (
    <Sheet visible={visible} title={heading} subtitle={tool ? text.toolStatus[tool.status] : undefined} onClose={onClose} closeLabel={strings.common.close} leading={back}>
      {page.kind === "list" && <StepList tools={tools} thought={thought} onOpen={setPage} />}
      {page.kind === "thought" && thought !== undefined && <Markdown text={thought} />}
      {tool && <StepPage tool={tool} scope={scope} readsWholeOutput={readsWholeOutput} />}
    </Sheet>
  );
}

function StepList({ tools, thought, onOpen }: { tools: ToolActivity[]; thought?: string; onOpen(page: StepsPage): void }) {
  const uiText = useText(), text = uiText.timeline, { colors, font } = useTheme(), workspacePath = useContext(WorkspacePath);
  const rows: { key: string; icon: IconName; verb?: string; words: string; code: boolean; status?: ToolActivity["status"]; page: StepsPage }[] = [
    ...(thought !== undefined ? [{ key: "thought", icon: "brain" as IconName, verb: uiText.workbench.thinking, words: thoughtCaption(thought) ?? "", code: false, page: { kind: "thought" } as StepsPage }] : []),
    ...tools.map((tool) => {
      const words = stepWords(tool, workspacePath);
      return { key: tool.id, icon: KIND_ICON[tool.kind ?? ""] ?? "sparkles" as IconName, verb: verbFor(tool, text), words: words.text, code: words.code, status: tool.status, page: { kind: "step", id: tool.id } as StepsPage };
    }),
  ];
  return (
    <View>
      {rows.map((row, index) => (
        <Pressable key={row.key} accessibilityRole="button" accessibilityLabel={[row.verb, row.words].filter(Boolean).join(" ")} onPress={() => onOpen(row.page)}
          style={({ pressed }) => [{ flexDirection: "row", gap: 12, minHeight: 48 }, pressed && { opacity: 0.6 }]}>
          {/* The icons joined by a hairline, one step under another. */}
          <View style={{ width: 22, alignItems: "center" }}>
            <View style={{ width: 1, height: 13, backgroundColor: index === 0 ? "transparent" : colors.lineStrong }} />
            <Icon name={row.icon} size={17} color={colors.muted} />
            <View style={{ width: 1, flex: 1, backgroundColor: index === rows.length - 1 ? "transparent" : colors.lineStrong }} />
          </View>
          <View style={{ flex: 1, flexDirection: "row", alignItems: "flex-start", gap: 8, paddingTop: 12, paddingBottom: 10 }}>
            <Text numberOfLines={2} style={[type.body, { flex: 1, color: colors.muted }]}>
              {!!row.verb && <Text style={{ color: colors.text2 }}>{row.verb} </Text>}
              <Text style={row.code ? { fontFamily: font.mono, fontSize: 13.5 } : undefined}>{row.words}</Text>
            </Text>
            {(row.status === "in_progress" || row.status === "pending") && <ActivityIndicator size="small" color={colors.muted} />}
            {row.status === "failed" && <Icon name="circleX" size={16} color={colors.danger} />}
          </View>
        </Pressable>
      ))}
    </View>
  );
}

/** A labelled box, as each part of Claude's step page is, with an action at its label's end. */
function Part({ label, action, children }: { label: string; action?: ReactNode; children: ReactNode }) {
  return (
    <View style={{ gap: 8 }}>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", minHeight: action ? 32 : undefined }}>
        <T variant="label" tone="muted">{label}</T>{action}
      </View>
      {children}
    </View>
  );
}

/** The command onto the clipboard, as the desktop's copy button does. */
function CopyCommand({ command }: { command: string }) {
  const strings = useStrings();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);
  return <IconButton icon={copied ? "check" : "copy"} label={copied ? strings.steps.copied : strings.steps.copy} size={32}
    onPress={() => { void Clipboard.setStringAsync(command).then(() => setCopied(true), () => undefined); }} />;
}

const TOKEN_COLOR: Record<CommandTokenKind, keyof Palette> = {
  name: "syntaxName", flag: "syntaxFlag", string: "syntaxString", var: "syntaxVar", number: "syntaxNumber", op: "syntaxOp", heredoc: "syntaxOp", comment: "syntaxComment",
};

/** The command in the desktop's colours, scrolling sideways rather than wrapping. */
export function CommandText({ command }: { command: string }) {
  const { colors, radius, font } = useTheme();
  return (
    <ScrollView horizontal nestedScrollEnabled showsHorizontalScrollIndicator={false} style={{ borderRadius: radius.md, backgroundColor: colors.code }} contentContainerStyle={{ padding: 14 }}>
      <Text selectable style={{ fontFamily: font.mono, fontSize: 13.5, lineHeight: 20, color: colors.onCode }}>
        {commandTokens(command).map((token, index) => token.kind
          ? <Text key={index} style={{ color: colors[TOKEN_COLOR[token.kind]] as string, fontStyle: token.kind === "comment" ? "italic" : "normal" }}>{token.text}</Text>
          : token.text)}
      </Text>
    </ScrollView>
  );
}

function StepPage({ tool, scope, readsWholeOutput }: { tool: ToolActivity; scope: RecordedScope; readsWholeOutput: boolean }) {
  const strings = useStrings(), text = useText().timeline, { colors, radius, font } = useTheme(), workspacePath = useContext(WorkspacePath);
  const detail = tool.detail;
  const running = tool.status === "pending" || tool.status === "in_progress";
  if (!detail) return <Note>{stepWords(tool, workspacePath).text}</Note>;
  if (detail.type !== "command") return <ToolDetails detail={detail} scope={scope} />;
  return (
    <View style={{ gap: 18 }}>
      {!!detail.description && <Part label={strings.steps.description}>
        <View style={{ borderRadius: radius.md, backgroundColor: colors.raised, padding: 14 }}><T selectable>{detail.description}</T></View>
      </Part>}
      <Part label={strings.steps.command} action={<CopyCommand command={displayCommand(detail.command)} />}>
        <CommandText command={displayCommand(detail.command)} />
        {!!detail.cwd && <Note icon="folder">{detail.cwd}</Note>}
      </Part>
      <Part label={strings.steps.output}>
        {detail.output
          ? <ScrollView nestedScrollEnabled style={{ maxHeight: 360, borderRadius: radius.md, backgroundColor: colors.code }}>
            <ScrollView horizontal nestedScrollEnabled showsHorizontalScrollIndicator={false} contentContainerStyle={{ padding: 14 }}>
              <Text selectable style={{ fontFamily: font.mono, fontSize: 13, lineHeight: 19, color: colors.onCode }}>{detail.output.text}</Text>
            </ScrollView>
          </ScrollView>
          : <Note>{running ? text.outputPending : text.noOutput}</Note>}
        {detail.output?.omittedBytes !== undefined && <Note>{text.omitted(formatAttachmentSize(detail.output.omittedBytes))}</Note>}
        {!running && !!detail.output?.omittedBytes && (readsWholeOutput || !!detail.output.outputReadable) && <WholeOutput toolCallId={tool.id} scope={scope} />}
      </Part>
      {detail.exit_code !== undefined && detail.exit_code !== 0 && <Note tone="danger">{text.exitCode(detail.exit_code)}</Note>}
      {/* What it did in Git, as the Agent reported it: a commit, a push, a pull request. */}
      {detail.gitOperation && <GitOperationNote operation={detail.gitOperation} />}
    </View>
  );
}
