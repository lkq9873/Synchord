import { formatAttachmentSize } from "./attachments";
import { referenceIcon } from "./FileMentionMenu";
import type { ContextMentionSummary } from "./generated/ContextMentionSummary";
import { Icon } from "./Icon";
import { useUiText } from "./locale";

/**
 * Antigravity's `@` references a message went with (the service records them
 * on `turn_started` and `turn_steered`), drawn as its files are: one chip
 * each, its name and its kind, so a reopened conversation still says what
 * the Agent was given beside the words.
 */
export function MessageReferences({ mentions }: { mentions?: ContextMentionSummary[] }) {
  const text = useUiText().fileMentions;
  if (!mentions?.length) return null;
  return <div className="message-attachments message-references">{mentions.map((mention) => {
    const kind = text.kinds[mention.kind] ?? mention.kind;
    const said = [mention.description, mention.serverName].filter(Boolean).join(" · ");
    return <span className="message-attachment" key={`${mention.kind}:${mention.id}`} title={said || undefined}>
      <Icon name={referenceIcon(mention.kind)} size={12} /><strong>{mention.label}</strong><small>{kind}</small>
      {mention.selectionBytes ? <small>{text.selection(formatAttachmentSize(mention.selectionBytes))}</small> : null}
    </span>;
  })}</div>;
}
