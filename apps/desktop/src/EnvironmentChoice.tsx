import type { AgentEnvironment } from "./desktopHostContract";
import { useUiText } from "./locale";

/**
 * Where the Agents run, asked once of a new Windows desktop that has both
 * WSL and the Windows service. In place of the start page until it is answered; Settings,
 * Connection and the connection drawer change it afterwards.
 */
export function EnvironmentChoice({ wslName, busy, onChoose }: {
  /** WSL as the person knows it: with its distribution's name where there is one. */
  wslName: string;
  busy: boolean;
  onChoose: (environment: AgentEnvironment) => void;
}) {
  const text = useUiText().setup.environment;
  return <section aria-label={text.question} className="new-conversation environment-choice">
    <div className="new-conversation-content">
      <h1>{text.question}</h1>
      <p className="environment-choice-lead">{text.lead}</p>
      <div className="environment-choice-cards">
        <button className="environment-card" disabled={busy} onClick={() => onChoose("windows")} type="button">
          <strong>Windows</strong>
          <small>{text.windowsBody}</small>
          <em>{text.windowsHint}</em>
        </button>
        <button className="environment-card" disabled={busy} onClick={() => onChoose("wsl")} type="button">
          <strong>{wslName}</strong>
          <small>{text.wslBody}</small>
          <em>{text.wslHint}</em>
        </button>
      </div>
      <p className="environment-choice-foot">{text.bothKept}</p>
    </div>
  </section>;
}
