import type { AgentEnvironment } from "./desktopHostContract";
import { useUiText } from "./locale";

/**
 * Where a Windows desktop runs the Agents, as Settings, Environment controls
 * it: the side the service runs on, and the other one a click away.
 * Switching restarts the service, which is said when the other side is
 * chosen, not beforehand (quieter explanations).
 * With both services running nothing is
 * switched: each side is shown with its own state, and one that is down is
 * started again; no side is the default.
 */
export interface EnvironmentControls {
  current: AgentEnvironment;
  /** WSL as the person knows it: with its distribution's name where there is one. */
  wslName: string;
  /** Without the Windows service in this build there is nothing to switch to. */
  windowsService: boolean;
  switching: boolean;
  /** Agents running now, which a switch stops. */
  running: number;
  /** Called once the person has confirmed (`EnvironmentSwitchConfirm`). */
  onSwitch: (environment: AgentEnvironment) => void;
  both?: {
    states: Partial<Record<AgentEnvironment, "disconnected" | "connecting" | "connected" | "failed">>;
    onConnect: (environment: AgentEnvironment) => void;
  };
}

/** What switching does, said where the other side was chosen, with the choice. */
export function EnvironmentSwitchConfirm({ name, running, onCancel, onConfirm }: {
  name: string;
  running: number;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const uiText = useUiText();
  return <div className="environment-switch-confirm" role="group" aria-label={uiText.connection.switchTo(name)}>
    <p>{uiText.connection.switchAsk(name, running)}</p>
    <div className="environment-switch-confirm-actions">
      <button className="button ghost compact" onClick={onCancel} type="button">{uiText.common.cancel}</button>
      <button className="button secondary compact" onClick={onConfirm} type="button">{uiText.connection.switchGo}</button>
    </div>
  </div>;
}
