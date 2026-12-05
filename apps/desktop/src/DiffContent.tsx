import { useMemo } from "react";

import { useUiText } from "./locale";

import { highlightCode } from "./highlight";

/** Lines past which a diff is still shown but no longer highlighted. */
const MAX_HIGHLIGHTED_DIFF_LINES = 2_000;

/** A line chosen for a comment: its side, its one-based number there. */
export interface DiffLinePick { side: "old" | "new"; line: number }

export function DiffContent({ compact = false, language, patch, onPickLine, picked, pickLabel }: {
  compact?: boolean;
  /** The changed file's language. Each code line is highlighted on its own. */
  language?: string;
  patch: string;
  /** Each numbered line can be chosen for a comment; Shift extends the choice. */
  onPickLine?: (pick: DiffLinePick, extend: boolean) => void;
  /** The lines chosen, drawn marked. */
  picked?: { side: "old" | "new"; start: number; end: number };
  pickLabel?: string;
}) {
  const text = useUiText().workspaceBrowser;
  const lines = patch.split("\n");
  const clipped = lines.length > 10_000;
  const visibleLines = clipped ? lines.slice(0, 10_000) : lines;
  const hasHunks = /^@@ -\d/m.test(patch);
  const highlighted = useMemo(() => {
    const candidates = patch.split("\n");
    if (!language || candidates.length > MAX_HIGHLIGHTED_DIFF_LINES) return undefined;
    return candidates.map((line) => {
      if (line.startsWith("@@") || line.startsWith("diff ") || line.startsWith("index ") || line.startsWith("--- ") || line.startsWith("+++ ")) return undefined;
      const sign = line[0] === "+" || line[0] === "-" || line[0] === " " ? line[0] : "";
      const code = highlightCode(line.slice(sign.length), language);
      return code === undefined ? undefined : { sign, code };
    });
  }, [language, patch]);
  let oldLine = 0;
  let newLine = 0;
  let oldRemaining = 0;
  let newRemaining = 0;
  return (
    <div className={`diff-content ${compact ? "compact" : ""}`}>
      {visibleLines.map((line, index) => {
        const hunk = line.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
        if (hunk) {
          oldLine = Number(hunk[1]); newLine = Number(hunk[3]);
          oldRemaining = Number(hunk[2] ?? 1); newRemaining = Number(hunk[4] ?? 1);
        }
        const inHunk = oldRemaining > 0 || newRemaining > 0;
        const kind = hunk
          ? "hunk"
          : (hasHunks && !inHunk) || line.startsWith("\\") || (!inHunk && /^(diff |index |--- |\+\+\+ )/.test(line))
            ? "meta"
            : line.startsWith("+")
              ? "addition"
              : line.startsWith("-")
                ? "deletion"
                : line.startsWith(" ") ? "context" : "meta";
        if (kind === "deletion" || kind === "context") oldRemaining -= 1;
        if (kind === "addition" || kind === "context") newRemaining -= 1;
        const oldNumber = inHunk && (kind === "deletion" || kind === "context") ? oldLine++ : undefined;
        const newNumber = inHunk && (kind === "addition" || kind === "context") ? newLine++ : undefined;
        const colored = highlighted?.[index];
        // A new-side number names an added or unchanged line; a removed one has only its old number.
        const pick: DiffLinePick | undefined = newNumber !== undefined ? { side: "new", line: newNumber } : oldNumber !== undefined ? { side: "old", line: oldNumber } : undefined;
        const marked = pick && picked && picked.side === pick.side && pick.line >= picked.start && pick.line <= picked.end;
        return <div className={`diff-line ${kind}${marked ? " is-picked" : ""}`} key={index}>{onPickLine && pick && <button aria-label={pickLabel} className="diff-line-pick" onClick={(event) => onPickLine(pick, event.shiftKey)} title={pickLabel} type="button">+</button>}<span className="diff-line-number">{oldNumber ?? ""}</span><span className="diff-line-number">{newNumber ?? ""}</span>{colored
          ? <span className="diff-line-content hljs">{colored.sign}<span dangerouslySetInnerHTML={{ __html: colored.code || " " }} /></span>
          : <span className="diff-line-content">{line || " "}</span>}</div>;
      })}
      {clipped && <div className="diff-line limit"><span className="diff-line-content">{text.diffClipped}</span></div>}
    </div>
  );
}
