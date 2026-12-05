import type { ConversationOccurrence } from "./generated/ConversationOccurrence";

/**
 * Where the conversation draws the text `session.searchOccurrences` searches: the person's own words, steered ones included,
 * and the Agent's answer -- never its tools, command output or thinking,
 * which sit deeper than the message body's own children.
 */
const SEARCHED: Readonly<Record<ConversationOccurrence["speaker"], string>> = {
  you: ".user-message .message-body > p",
  // An ended answer open to comments is wrapped in its passage (FeedbackUi.tsx).
  agent: ".agent-message .message-body > .rich-message, .agent-message .message-body > .answer-passage > .rich-message",
};

/** Elements whose start begins a new line of text: a match never runs from one into the next. */
const BLOCKS = new Set(["P", "LI", "PRE", "H1", "H2", "H3", "H4", "H5", "H6", "BLOCKQUOTE", "TD", "TH", "TR", "DIV", "UL", "OL", "TABLE"]);

/** The searched text of a conversation, or of one turn by one speaker, in document order. */
export function searchedElements(root: ParentNode, speaker?: ConversationOccurrence["speaker"]): Element[] {
  const selector = speaker ? SEARCHED[speaker] : `${SEARCHED.you}, ${SEARCHED.agent}`;
  return [...root.querySelectorAll(selector)];
}

/** The turn's own group in the drawn conversation. */
export function turnElement(root: ParentNode, turnId: string): Element | undefined {
  return [...root.querySelectorAll("[data-turn-id]")].find((element) => element.getAttribute("data-turn-id") === turnId);
}

/** One character folded as the service folds it -- Unicode lower case -- where that keeps its length. */
function fold(text: string, caseSensitive: boolean): string {
  if (caseSensitive) return text;
  let folded = "";
  for (const character of text) {
    const lower = character.toLowerCase();
    folded += lower.length === character.length ? lower : character;
  }
  return folded;
}

function blockOf(node: Node, within: Element): Element {
  for (let element = node.parentElement; element && element !== within; element = element.parentElement) {
    if (BLOCKS.has(element.tagName)) return element;
  }
  return within;
}

/**
 * Every match of `query` in these elements as a DOM range, non-overlapping and
 * in document order. Each element is searched alone, its text nodes joined so
 * that a word split by markup (`**bold**`, a link) is found, with a line
 * between blocks so that one paragraph's end and the next one's start never
 * make a match together.
 */
export function textRanges(elements: readonly Element[], query: string, caseSensitive = false): Range[] {
  const needle = fold(query, caseSensitive);
  if (!needle) return [];
  const ranges: Range[] = [];
  for (const element of elements) {
    const owner = element.ownerDocument;
    const walker = owner.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    const nodes: Text[] = [];
    // For each character of `text`: its node (-1 for a block's break) and its offset there.
    const nodeAt: number[] = [];
    const offsetAt: number[] = [];
    let text = "";
    let block: Element | undefined;
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const value = (node as Text).data;
      if (!value) continue;
      const own = blockOf(node, element);
      if (block && own !== block) { text += "\n"; nodeAt.push(-1); offsetAt.push(0); }
      block = own;
      nodes.push(node as Text);
      text += value;
      for (let offset = 0; offset < value.length; offset += 1) { nodeAt.push(nodes.length - 1); offsetAt.push(offset); }
    }
    const haystack = fold(text, caseSensitive);
    for (let found = haystack.indexOf(needle); found >= 0; found = haystack.indexOf(needle, found + needle.length)) {
      const last = found + needle.length - 1;
      if (nodeAt.slice(found, last + 1).includes(-1)) continue;
      const range = owner.createRange();
      range.setStart(nodes[nodeAt[found]], offsetAt[found]);
      range.setEnd(nodes[nodeAt[last]], offsetAt[last] + 1);
      ranges.push(range);
    }
  }
  return ranges;
}

/**
 * Where an occurrence is drawn: its turn, and the range of its words there --
 * the same ordinal among its turn's matches by the same speaker as among the
 * service's occurrences, which come in the conversation's order. Markdown can
 * show fewer matches than its source has (a link's address is not drawn); the
 * last drawn one then stands in, and the turn is there to scroll to.
 */
export function occurrencePlace(root: ParentNode, occurrences: readonly ConversationOccurrence[], index: number, query: string, caseSensitive = false): { turn?: Element; range?: Range } {
  const occurrence = occurrences[index];
  if (!occurrence?.turnId) return {};
  const turn = turnElement(root, occurrence.turnId);
  if (!turn) return {};
  const ordinal = occurrences.slice(0, index).filter((other) => other.turnId === occurrence.turnId && other.speaker === occurrence.speaker).length;
  const ranges = textRanges(searchedElements(turn, occurrence.speaker), query, caseSensitive);
  return { turn, range: ranges[ordinal] ?? ranges.at(-1) };
}

interface HighlightRegistry { set(name: string, highlight: unknown): void; delete(name: string): void }
const registry = (): HighlightRegistry | undefined => (globalThis as { CSS?: { highlights?: HighlightRegistry } }).CSS?.highlights;
const HighlightType = (): (new (...ranges: Range[]) => unknown) | undefined => (globalThis as { Highlight?: new (...ranges: Range[]) => unknown }).Highlight;

/**
 * Mark every match, and the current one more strongly, with the browser's own
 * text highlights (`::highlight`): nothing in the drawn conversation changes,
 * so React's nodes stay its own. Where the browser has none, nothing is marked.
 */
export function paintMatches(all: readonly Range[], current?: Range): boolean {
  const highlights = registry();
  const Highlight = HighlightType();
  if (!highlights || !Highlight) return false;
  highlights.set("conversation-find", new Highlight(...all));
  if (current) highlights.set("conversation-find-current", new Highlight(current));
  else highlights.delete("conversation-find-current");
  return true;
}

export function clearMatches() {
  const highlights = registry();
  highlights?.delete("conversation-find");
  highlights?.delete("conversation-find-current");
}
