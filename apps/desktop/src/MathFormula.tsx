import katex from "katex";
import "katex/contrib/copy-tex";
import "katex/dist/katex.min.css";
import { memo } from "react";

/** Formulas already drawn: an answer is parsed again with every chunk that streams in. */
const drawn = new Map<string, string>();
const KEPT = 500;

function drawing(tex: string, display: boolean): string {
  const key = `${display ? "display" : "inline"}:${tex}`;
  const kept = drawn.get(key);
  if (kept !== undefined) {
    drawn.delete(key);
    drawn.set(key, kept);
    return kept;
  }
  // An Agent's words: `trust` stays off, so a formula cannot make a link or
  // load anything, and one KaTeX cannot read is shown as it was written.
  const html = katex.renderToString(tex, { displayMode: display, throwOnError: false, strict: "ignore", trust: false });
  drawn.set(key, html);
  const oldest = drawn.keys().next().value;
  if (drawn.size > KEPT && oldest !== undefined) drawn.delete(oldest);
  return html;
}

/** A formula in an answer, loaded with KaTeX the first time one is shown (RichMessage.tsx). */
function MathFormulaView({ tex, display }: { tex: string; display: boolean }) {
  return <span className={display ? "math-formula is-display" : "math-formula"} dangerouslySetInnerHTML={{ __html: drawing(tex, display) }} />;
}

export default memo(MathFormulaView);
