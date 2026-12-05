import type { AlignedOutcome } from "./resultAlignment";
import { useUiText } from "./locale";
import type { WorkflowTurn } from "./workflowPresentation";

export interface ComparisonSide {
  agentName: string;
  title: string;
  workspacePath: string;
  status?: string;
  turns: WorkflowTurn[];
}

function Side({ side }: { side: ComparisonSide }) {
  const uiText = useUiText();
  return <section className="comparison-side">
    <header>
      <strong>{side.title}</strong>
      <span>{side.agentName}{side.status ? ` · ${side.status}` : ""}</span>
      <small>{side.workspacePath}</small>
    </header>
    <div className="comparison-turns">
      {side.turns.length === 0 ? <div className="file-state">{uiText.comparison.emptyTurns}</div> : side.turns.map((turn, index) => <article className="comparison-turn" key={turn.turnId}>
        <div><span>You · {index + 1}</span><p>{turn.prompt}</p></div>
        <div><span>{side.agentName}{turn.status ? ` · ${turn.status}` : ""}</span><pre>{turn.response || uiText.comparison.noText}</pre></div>
      </article>)}
    </div>
  </section>;
}

export function comparisonSidesFromOutcomes(outcomes: AlignedOutcome[]): ComparisonSide[] {
  return outcomes.map((outcome) => ({
    agentName: outcome.agentName,
    title: outcome.label,
    workspacePath: outcome.workspacePath,
    status: outcome.status,
    turns: outcome.prompt || outcome.response
      ? [{ turnId: outcome.turnId ?? outcome.key, prompt: outcome.prompt ?? "", response: outcome.response ?? "", status: outcome.status }]
      : [],
  }));
}

export function ComparisonPanel({
  onClose,
  sides,
  subtitle,
  title,
}: {
  onClose: () => void;
  sides: ComparisonSide[];
  subtitle?: string;
  title?: string;
}) {
  const uiText = useUiText();
  const columns = Math.min(Math.max(sides.length, 1), 4);
  const resolvedTitle = title ?? uiText.comparison.title;
  const resolvedSubtitle = subtitle ?? uiText.comparison.subtitle;
  return <section className="comparison-panel">
    <div className="file-toolbar">
      <div>
        <span className="section-label">{uiText.comparison.kicker}</span>
        <strong>{resolvedTitle}</strong>
        <small>{resolvedSubtitle}</small>
      </div>
      <button className="button secondary" onClick={onClose} type="button">{uiText.comparison.back}</button>
    </div>
    <div className="comparison-grid" style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}>
      {sides.map((side) => <Side key={`${side.title}:${side.workspacePath}`} side={side} />)}
    </div>
  </section>;
}
