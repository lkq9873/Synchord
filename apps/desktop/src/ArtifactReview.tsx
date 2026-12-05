import { createContext } from "react";

import { Icon } from "./Icon";
import { useUiText } from "./locale";
import type { ArtifactLineComment } from "./generated/ArtifactLineComment";

/**
 * A comment on words of a document an Agent wrote for review (Antigravity's
 * implementation plan), waiting to go with the next message as its review.
 */
export interface PendingArtifactComment {
  id: string;
  /** The document's name; its URI is asked of the service when the review is sent. */
  artifactName: string;
  /** The words selected, as the page shows them. */
  quote: string;
  comment: string;
  /** Where the words are in the document as the Agent wrote it, when the page could say. */
  startLine?: number;
  endLine?: number;
}

/** What a conversation's documents offer while their review is open. */
export interface ArtifactReview {
  pending: readonly PendingArtifactComment[];
  add: (comment: Omit<PendingArtifactComment, "id">) => void;
  /** The plan approved (its own app's Proceed), with the comments gathered for it. */
  approve: (artifactName: string) => void;
}

/** Given by the conversation whose Agent takes reviews of its documents: Antigravity's. */
export const ArtifactReviewContext = createContext<ArtifactReview | undefined>(undefined);

/** The 1-based lines a passage of a source spans, from its UTF-16 offsets. */
export function sourceLines(source: string, start: number, end: number): { startLine: number; endLine: number } {
  const line = (offset: number) => source.slice(0, offset).split("\n").length;
  return { startLine: line(start), endLine: line(Math.max(start, end - 1)) };
}

const squash = (text: string) => text.replace(/\s+/g, " ").trim();

/**
 * A review's comments as the service takes them, each on its document's URI:
 * a passage's lines with the words selected, or, where the page could not
 * place them, a comment on the whole document that quotes them. A comment
 * whose document is not found is left out; the caller says so.
 */
export function wireComments(pending: readonly PendingArtifactComment[], uriOf: (name: string) => string | undefined): ArtifactLineComment[] {
  return pending.flatMap((each): ArtifactLineComment[] => {
    const artifactUri = uriOf(each.artifactName);
    if (!artifactUri) return [];
    return [each.startLine
      ? { artifactUri, startLine: each.startLine, endLine: each.endLine ?? each.startLine, selectedText: each.quote, comment: each.comment }
      : { artifactUri, comment: `“${squash(each.quote)}” ${each.comment}` }];
  });
}

/**
 * The comments waiting above the composer: what each is on and says, each
 * removable, all cleared at once; they go with the next message.
 */
export function ArtifactReviewTray({ comments, onRemove, onClear }: {
  comments: readonly PendingArtifactComment[];
  onRemove: (id: string) => void;
  onClear: () => void;
}) {
  const text = useUiText().artifactReview;
  const names = [...new Set(comments.map((each) => each.artifactName))].join(", ");
  return <div aria-label={text.tray} className="artifact-review-tray" role="group">
    <header>
      <strong>{text.count(comments.length)}</strong>
      <span>{text.withNext(names)}</span>
      <button className="button ghost compact" onClick={onClear} type="button">{text.clear}</button>
    </header>
    <ul>{comments.map((each) => <li key={each.id}>
      <span className="artifact-review-quote" title={each.quote}>“{squash(each.quote)}”</span>
      <span className="artifact-review-comment">{each.comment}</span>
      <button aria-label={text.remove(each.comment)} className="icon-button small" onClick={() => onRemove(each.id)} title={text.remove(each.comment)} type="button"><Icon name="close" size={12} /></button>
    </li>)}</ul>
  </div>;
}
