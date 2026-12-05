import { memo, useMemo, type ReactNode } from "react";
import { Linking, ScrollView, Text, View } from "react-native";
import { Icon } from "./icons";
import { useText } from "./strings";
import { type, useTheme } from "./theme";

/*
 * The Markdown an Agent writes in a reply, rendered with native views. It is a
 * deliberately small reading of CommonMark/GFM: blocks (paragraphs, headings,
 * fenced code, quotes, nested and task lists, tables, rules) and inline code,
 * strong, emphasis, strikethrough, links and bare URLs. A line break the Agent
 * wrote stays a line break, which reads better in Chinese and Japanese than
 * joining lines with spaces. Raw HTML stays text.
 */
export type Inline =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "strong" | "em" | "strike"; children: Inline[] }
  | { kind: "link"; href: string; children: Inline[] };
export type Block =
  | { kind: "paragraph"; inline: Inline[] }
  | { kind: "heading"; level: number; inline: Inline[] }
  | { kind: "code"; lang: string; text: string }
  | { kind: "quote"; blocks: Block[]; alert?: AlertKind }
  | { kind: "list"; ordered: boolean; start: number; items: Array<{ blocks: Block[]; checked?: boolean }> }
  | { kind: "table"; header: Inline[][]; rows: Inline[][][]; align: Array<"left" | "center" | "right" | undefined> }
  | { kind: "rule" };

/** GitHub's alerts (`> [!IMPORTANT]`), which Antigravity's plans write: drawn with their kind's name, as the desktop's `markdownAlerts.ts`. */
export type AlertKind = "note" | "tip" | "important" | "warning" | "caution";
const ALERT = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][ \t]*(.*)$/i;
const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)[^`]*$/;
const HEADING = /^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
const QUOTE = /^ {0,3}> ?/;
const ITEM = /^( {0,3})([-*+]|\d{1,9}[.)])([ \t]+|$)(.*)$/;
const DELIMITER_ROW = /^ {0,3}\|?[ \t]*:?-+:?[ \t]*(\|[ \t]*:?-+:?[ \t]*)*\|?[ \t]*$/;
const blank = (line: string) => !line.trim();
/** Leading width in columns, a tab reaching the next multiple of four. */
function indentOf(line: string): number {
  let width = 0;
  for (const c of line) {
    if (c === " ") width++;
    else if (c === "\t") width += 4 - (width % 4);
    else break;
  }
  return width;
}
/** The line with `columns` of its indentation removed. */
const dedent = (line: string, columns: number) => " ".repeat(Math.max(0, indentOf(line) - columns)) + line.replace(/^[ \t]+/, "");

function interrupts(line: string): boolean {
  if (FENCE.test(line) || HEADING.test(line) || QUOTE.test(line) || RULE.test(line)) return true;
  const item = ITEM.exec(line);
  // An ordered item interrupts a paragraph only when it starts at 1.
  return !!item && !!item[4].trim() && (!/\d/.test(item[2]) || parseInt(item[2], 10) === 1);
}

function cells(row: string): string[] {
  let text = row.trim();
  if (text.startsWith("|")) text = text.slice(1);
  if (text.endsWith("|") && !text.endsWith("\\|")) text = text.slice(0, -1);
  const out: string[] = [];
  let current = "";
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "\\" && text[i + 1] === "|") { current += "|"; i++; continue; }
    if (text[i] === "|") { out.push(current.trim()); current = ""; continue; }
    current += text[i];
  }
  out.push(current.trim());
  return out;
}

export function parseBlocks(lines: string[]): Block[] {
  const blocks: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (blank(line)) { i++; continue; }
    const fence = FENCE.exec(line);
    if (fence) {
      const marker = fence[1], indent = line.match(/^ */)![0].length, body: string[] = [];
      i++;
      while (i < lines.length && !new RegExp(`^ {0,3}${marker[0] === "`" ? "`" : "~"}{${marker.length},}[ \\t]*$`).test(lines[i])) {
        body.push(lines[i].replace(new RegExp(`^ {0,${indent}}`), "")); i++;
      }
      i++;
      blocks.push({ kind: "code", lang: fence[2] ?? "", text: body.join("\n") });
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) { blocks.push({ kind: "heading", level: heading[1].length, inline: parseInline(heading[2] ?? "") }); i++; continue; }
    if (RULE.test(line)) { blocks.push({ kind: "rule" }); i++; continue; }
    if (QUOTE.test(line)) {
      const inner: string[] = [];
      while (i < lines.length && !blank(lines[i]) && (QUOTE.test(lines[i]) || (inner.length > 0 && !interrupts(lines[i])))) {
        inner.push(lines[i].replace(QUOTE, "")); i++;
      }
      const alert = inner.length > 0 ? ALERT.exec(inner[0]) : null;
      if (alert) { if (alert[2].trim()) inner[0] = alert[2]; else inner.shift(); }
      blocks.push(alert ? { kind: "quote", blocks: parseBlocks(inner), alert: alert[1].toLowerCase() as AlertKind } : { kind: "quote", blocks: parseBlocks(inner) });
      continue;
    }
    const item = ITEM.exec(line);
    if (item) { i = parseList(lines, i, blocks); continue; }
    if (line.includes("|") && i + 1 < lines.length && DELIMITER_ROW.test(lines[i + 1]) && lines[i + 1].includes("-")) {
      const header = cells(line), align = cells(lines[i + 1]).map((cell) =>
        cell.startsWith(":") && cell.endsWith(":") ? "center" as const : cell.endsWith(":") ? "right" as const : cell.startsWith(":") ? "left" as const : undefined);
      const rows: Inline[][][] = [];
      i += 2;
      while (i < lines.length && !blank(lines[i]) && lines[i].includes("|")) {
        const row = cells(lines[i]);
        rows.push(header.map((_, column) => parseInline(row[column] ?? "")));
        i++;
      }
      blocks.push({ kind: "table", header: header.map((cell) => parseInline(cell)), rows, align });
      continue;
    }
    const paragraph: string[] = [line.trim()];
    i++;
    while (i < lines.length && !blank(lines[i]) && !interrupts(lines[i])) { paragraph.push(lines[i].trim()); i++; }
    blocks.push({ kind: "paragraph", inline: parseInline(paragraph.join("\n")) });
  }
  return blocks;
}

function parseList(lines: string[], start: number, blocks: Block[]): number {
  const first = ITEM.exec(lines[start])!;
  const ordered = /\d/.test(first[2]), delimiter = first[2].slice(-1), baseIndent = first[1].length;
  const items: Array<{ blocks: Block[]; checked?: boolean }> = [];
  let i = start;
  while (i < lines.length) {
    const item = ITEM.exec(lines[i]);
    if (!item || item[1].length > baseIndent + 3 || /\d/.test(item[2]) !== ordered || item[2].slice(-1) !== delimiter) break;
    const content = item[1].length + item[2].length + Math.min(Math.max(item[3].length, 1), 4);
    const body: string[] = [item[4]];
    i++;
    while (i < lines.length) {
      const next = lines[i];
      if (blank(next)) {
        // A blank line continues the item only if what follows is indented into it.
        const after = lines.slice(i + 1).find((candidate) => !blank(candidate));
        if (after !== undefined && indentOf(after) >= content) { body.push(""); i++; continue; }
        break;
      }
      if (indentOf(next) >= content) { body.push(dedent(next, content)); i++; continue; }
      const sibling = ITEM.exec(next);
      if (sibling && sibling[1].length <= baseIndent + 3) break;
      if (interrupts(next)) break;
      body.push(next.trim()); i++;
    }
    const task = /^\[([ xX])\][ \t]+/.exec(body[0]);
    if (task) body[0] = body[0].slice(task[0].length);
    items.push({ blocks: parseBlocks(body), ...(task ? { checked: task[1] !== " " } : {}) });
    // Skip the blank lines between items of one list.
    let peek = i;
    while (peek < lines.length && blank(lines[peek])) peek++;
    const again = peek < lines.length ? ITEM.exec(lines[peek]) : null;
    if (peek > i && again && again[1].length <= baseIndent + 3 && /\d/.test(again[2]) === ordered && again[2].slice(-1) === delimiter) i = peek;
  }
  blocks.push({ kind: "list", ordered, start: ordered ? parseInt(first[2], 10) : 1, items });
  return i;
}

const PUNCTUATION = /[!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~]/;
// ASCII only: a URL followed directly by Chinese or Japanese text ends there.
const URL_START = /^https?:\/\/[^\s<>"`\u0080-\uffff]+/i;

function trimUrl(url: string): string {
  let end = url.length;
  while (end > 0 && /[.,;:!?*_~'"]/.test(url[end - 1])) end--;
  let text = url.slice(0, end);
  // A closing parenthesis belongs to the URL only when it has an opener there.
  while (text.endsWith(")") && (text.match(/\(/g)?.length ?? 0) < (text.match(/\)/g)?.length ?? 0)) text = text.slice(0, -1);
  return text;
}

/** Find the closing delimiter for an opener at `from`, not preceded by space. */
function closing(text: string, marker: string, from: number): number {
  let i = from;
  while (i < text.length) {
    if (text[i] === "\\") { i += 2; continue; }
    if (text[i] === "`") {
      const run = /^`+/.exec(text.slice(i))![0], end = text.indexOf(run, i + run.length);
      i = end < 0 ? i + run.length : end + run.length; continue;
    }
    if (text.startsWith(marker, i) && i > from && !/\s/.test(text[i - 1])) {
      if (marker.length === 1 && text[i + 1] === marker) { i += 2; continue; }
      return i;
    }
    i++;
  }
  return -1;
}

export function parseInline(text: string): Inline[] {
  const out: Inline[] = [];
  let buffer = "";
  const flush = () => { if (buffer) { out.push({ kind: "text", text: buffer }); buffer = ""; } };
  let i = 0;
  while (i < text.length) {
    const c = text[i];
    if (c === "\\" && i + 1 < text.length && PUNCTUATION.test(text[i + 1])) { buffer += text[i + 1]; i += 2; continue; }
    if (c === "`") {
      const run = /^`+/.exec(text.slice(i))![0], end = text.indexOf(run, i + run.length);
      if (end > 0 && text[end + run.length] !== "`") {
        let code = text.slice(i + run.length, end).replace(/\n/g, " ");
        if (code.length > 2 && code.startsWith(" ") && code.endsWith(" ")) code = code.slice(1, -1);
        flush(); out.push({ kind: "code", text: code }); i = end + run.length; continue;
      }
      buffer += run; i += run.length; continue;
    }
    if ((c === "*" || c === "_" || c === "~") && text[i + 1] === c && text[i + 2] !== undefined && !/\s/.test(text[i + 2])) {
      const marker = c + c, end = closing(text, marker, i + 2);
      if (end > 0 && (c !== "_" || !/[\p{L}\p{N}]/u.test(text[end + 2] ?? ""))) {
        flush(); out.push({ kind: c === "~" ? "strike" : "strong", children: parseInline(text.slice(i + 2, end)) }); i = end + 2; continue;
      }
    }
    if ((c === "*" || c === "_") && text[i + 1] !== undefined && !/\s/.test(text[i + 1]) && text[i + 1] !== c
      && (c === "*" || !/[\p{L}\p{N}]/u.test(text[i - 1] ?? ""))) {
      const end = closing(text, c, i + 1);
      if (end > 0 && (c !== "_" || !/[\p{L}\p{N}]/u.test(text[end + 1] ?? ""))) {
        flush(); out.push({ kind: "em", children: parseInline(text.slice(i + 1, end)) }); i = end + 1; continue;
      }
    }
    if (c === "[") {
      const label = matchBracket(text, i);
      if (label > 0 && text[label + 1] === "(") {
        const close = matchParen(text, label + 1);
        if (close > 0) {
          const target = text.slice(label + 2, close).trim().replace(/^<(.*)>$/, "$1").split(/\s+/)[0];
          flush(); out.push({ kind: "link", href: target, children: parseInline(text.slice(i + 1, label)) }); i = close + 1; continue;
        }
      }
    }
    if (c === "<") {
      const auto = /^<(https?:\/\/[^\s>]+|mailto:[^\s>]+)>/i.exec(text.slice(i));
      if (auto) { flush(); out.push({ kind: "link", href: auto[1], children: [{ kind: "text", text: auto[1].replace(/^mailto:/i, "") }] }); i += auto[0].length; continue; }
    }
    if ((c === "h" || c === "H") && !/[A-Za-z0-9]/.test(text[i - 1] ?? "")) {
      const bare = URL_START.exec(text.slice(i));
      if (bare) {
        const url = trimUrl(bare[0]);
        flush(); out.push({ kind: "link", href: url, children: [{ kind: "text", text: url }] }); i += url.length; continue;
      }
    }
    buffer += c; i++;
  }
  flush();
  return out;
}

function matchBracket(text: string, open: number): number {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "\\") { i++; continue; }
    if (text[i] === "`") { const run = /^`+/.exec(text.slice(i))![0], end = text.indexOf(run, i + run.length); if (end > 0) { i = end + run.length - 1; continue; } }
    if (text[i] === "[") depth++;
    if (text[i] === "]" && --depth === 0) return i;
  }
  return -1;
}
function matchParen(text: string, open: number): number {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "\\") { i++; continue; }
    if (text[i] === "\n") return -1;
    if (text[i] === "(") depth++;
    if (text[i] === ")" && --depth === 0) return i;
  }
  return -1;
}

export function parseMarkdown(text: string): Block[] {
  return parseBlocks(text.replace(/\r\n?/g, "\n").split("\n"));
}

/** Only web and mail links open, in the phone's own apps. */
function openable(href: string): boolean {
  return /^(https?:\/\/|mailto:)/i.test(href);
}

function InlineText({ nodes, mono }: { nodes: Inline[]; mono: string }): ReactNode {
  const { colors } = useTheme();
  return nodes.map((node, index) => {
    switch (node.kind) {
      case "text": return node.text;
      case "code": return <Text key={index} style={{ fontFamily: mono, fontSize: 13.5, color: colors.onCode, backgroundColor: colors.code }}>{` ${node.text} `}</Text>;
      case "strong": return <Text key={index} style={{ fontWeight: "700" }}><InlineText nodes={node.children} mono={mono} /></Text>;
      case "em": return <Text key={index} style={{ fontStyle: "italic" }}><InlineText nodes={node.children} mono={mono} /></Text>;
      case "strike": return <Text key={index} style={{ textDecorationLine: "line-through" }}><InlineText nodes={node.children} mono={mono} /></Text>;
      case "link": return <Text key={index} accessibilityRole="link" style={{ textDecorationLine: "underline", color: colors.text }}
        onPress={openable(node.href) ? () => { void Linking.openURL(node.href).catch(() => undefined); } : undefined}><InlineText nodes={node.children} mono={mono} /></Text>;
    }
  });
}

const HEADING_SIZE = [0, 21, 19, 17, 16, 15, 15];

function BlockView({ block, color, small = false }: { block: Block; color: string; small?: boolean }) {
  const { colors, radius, font } = useTheme(), alerts = useText().timeline.alerts;
  const reading = small ? type.small : type.body;
  switch (block.kind) {
    case "paragraph":
      return <Text selectable style={[reading, { color }]}><InlineText nodes={block.inline} mono={font.mono} /></Text>;
    case "heading":
      return <Text selectable accessibilityRole="header" style={{ color: colors.text, fontSize: HEADING_SIZE[block.level], lineHeight: HEADING_SIZE[block.level] + 7,
        fontWeight: "700", marginTop: 2 }}><InlineText nodes={block.inline} mono={font.mono} /></Text>;
    case "code":
      return (
        <View style={{ borderRadius: radius.md, backgroundColor: colors.code, borderWidth: 1, borderColor: colors.line, overflow: "hidden" }}>
          {!!block.lang && <Text style={[type.caption, { color: colors.muted, paddingHorizontal: 12, paddingTop: 8 }]}>{block.lang}</Text>}
          <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ paddingHorizontal: 12, paddingVertical: block.lang ? 6 : 10, paddingBottom: 10 }}>
            <Text selectable style={{ fontFamily: font.mono, fontSize: 13, lineHeight: 19, color: colors.onCode }}>{block.text}</Text>
          </ScrollView>
        </View>
      );
    case "quote":
      return <View style={{ borderLeftWidth: 3, borderLeftColor: colors.lineStrong, paddingLeft: 12, gap: 8 }}>
        {!!block.alert && <Text style={[type.smallStrong, { color: colors.text2 }]}>{alerts[block.alert]}</Text>}
        {block.blocks.map((inner, index) => <BlockView key={index} block={inner} color={colors.text2} small={small} />)}
      </View>;
    case "list":
      return (
        <View style={{ gap: 4 }}>
          {block.items.map((item, index) => (
            <View key={index} style={{ flexDirection: "row", gap: 6 }}>
              <View style={{ minWidth: block.ordered ? 22 : 14, alignItems: "flex-end", paddingTop: item.checked === undefined ? 0 : 3 }}>
                {item.checked !== undefined
                  ? <View style={{ width: 16, height: 16, borderRadius: 4, borderWidth: 1.5, borderColor: colors.muted, alignItems: "center", justifyContent: "center",
                    backgroundColor: item.checked ? colors.text2 : "transparent" }}>{item.checked && <Icon name="check" size={12} color={colors.bg} strokeWidth={3} />}</View>
                  : <Text style={[reading, { color: colors.muted }]}>{block.ordered ? `${block.start + index}.` : "•"}</Text>}
              </View>
              <View style={{ flex: 1, gap: 6 }}>{item.blocks.map((inner, nested) => <BlockView key={nested} block={inner} color={color} small={small} />)}</View>
            </View>
          ))}
        </View>
      );
    case "table":
      return (
        <ScrollView horizontal showsHorizontalScrollIndicator={false}>
          <View style={{ borderWidth: 1, borderColor: colors.line, borderRadius: radius.sm, overflow: "hidden" }}>
            {[block.header, ...block.rows].map((row, rowIndex) => (
              <View key={rowIndex} style={{ flexDirection: "row", backgroundColor: rowIndex === 0 ? colors.raised : "transparent",
                borderTopWidth: rowIndex === 0 ? 0 : 1, borderTopColor: colors.line }}>
                {row.map((cell, column) => (
                  <View key={column} style={{ minWidth: 72, maxWidth: 240, paddingHorizontal: 10, paddingVertical: 7, borderLeftWidth: column === 0 ? 0 : 1, borderLeftColor: colors.line }}>
                    <Text selectable style={[type.small, { color: colors.text, fontWeight: rowIndex === 0 ? "600" : "400", textAlign: block.align[column] ?? "left" }]}>
                      <InlineText nodes={cell} mono={font.mono} />
                    </Text>
                  </View>
                ))}
              </View>
            ))}
          </View>
        </ScrollView>
      );
    case "rule":
      return <View style={{ height: 1, backgroundColor: colors.line, marginVertical: 4 }} />;
  }
}

/** `small`: a size under the answer's, as an opened thought reads on the desktop. */
export const Markdown = memo(function Markdown({ text, color, small = false }: { text: string; color?: string; small?: boolean }) {
  const { colors } = useTheme();
  const blocks = useMemo(() => parseMarkdown(text), [text]);
  return <View style={{ gap: small ? 8 : 10 }}>{blocks.map((block, index) => <BlockView key={index} block={block} color={color ?? colors.text} small={small} />)}</View>;
});
