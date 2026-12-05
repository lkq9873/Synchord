/**
 * GitHub's alerts in Markdown (`> [!IMPORTANT]` and the like), which
 * Antigravity's plans write: the marker taken off the quote's first words and
 * kept on the quote as `data-alert`, so the quote is drawn with its kind's
 * name rather than with the marker as text.
 */
export const ALERT_KINDS = ["note", "tip", "important", "warning", "caution"] as const;
export type AlertKind = typeof ALERT_KINDS[number];

const MARKER = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][ \t]*(?:\r?\n|$)?/i;

interface MdNode { type?: string; value?: string; children?: MdNode[]; data?: { hProperties?: Record<string, unknown> } }

export function remarkAlerts() {
  const walk = (node: MdNode) => {
    if (node.type === "blockquote") {
      const first = node.children?.[0];
      const text = first?.type === "paragraph" ? first.children?.[0] : undefined;
      const found = text?.type === "text" && typeof text.value === "string" ? MARKER.exec(text.value) : null;
      if (text && found) {
        text.value = text.value!.slice(found[0].length);
        node.data = { ...node.data, hProperties: { ...node.data?.hProperties, dataAlert: found[1].toLowerCase() } };
      }
    }
    for (const child of node.children ?? []) walk(child);
  };
  return (tree: MdNode) => { walk(tree); };
}
