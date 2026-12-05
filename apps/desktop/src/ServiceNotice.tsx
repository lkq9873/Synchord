import type { AgentEnvironment } from "./desktopHostContract";
import type { ConnectionState } from "./machineStatus";
import { useUiText } from "./locale";

/** How one side's service is, as the host reports it. */
export type ServiceSideState = "disconnected" | "connecting" | "connected" | "failed";

export interface NoticeSide {
  side: AgentEnvironment;
  /** As the person knows it: Windows, or WSL with its distribution. */
  name: string;
  state?: ServiceSideState;
}

/**
 * What the corner says about the services, which is nothing while they all
 * answer (a quieter corner): one line above their
 * name while one does not, with what brings it back, gone once it is back.
 * What the drawer held -- each side's state, rescanning, disconnecting -- is
 * in Settings, Environment, which the line's words open.
 */
export function ServiceNotice({ busy, connection, label, onConnect, onConnectSide, onOpenSettings, sides }: {
  busy: boolean;
  connection: ConnectionState;
  /** The whole connection's state in the workbench's words: connecting, rescanning. */
  label: string;
  onConnect: () => void;
  onConnectSide?: (side: AgentEnvironment) => void;
  onOpenSettings: () => void;
  /** Both services running: each side and how it is. */
  sides?: NoticeSide[];
}) {
  const text = useUiText();
  if (connection === "connecting") {
    return <div className="service-notice" role="status"><i className="service-notice-dot connecting" /><span className="service-notice-words">{label}</span></div>;
  }
  const down = connection === "connected" ? sides?.find((entry) => entry.state !== "connected") : undefined;
  if (connection === "connected" && !down) return null;
  const starting = down?.state === "connecting";
  const words = !down ? text.connection.notConnected : starting ? text.connection.sideStartingNotice(down.name) : text.connection.sideDown(down.name);
  const reconnect = !down ? onConnect : onConnectSide && !starting ? () => onConnectSide(down.side) : undefined;
  return <div className="service-notice" role="status">
    <i className={`service-notice-dot${starting ? " connecting" : ""}`} />
    <button className="service-notice-words" onClick={onOpenSettings} title={text.workbench.connectionSettings} type="button">{words}</button>
    {reconnect && <button className="service-notice-action" disabled={busy} onClick={reconnect} type="button">{text.connection.reconnect}</button>}
  </div>;
}

/** Whether the corner has something to say; the person's picture carries a dot while it does. */
export function serviceNeedsAttention(connection: ConnectionState, sides?: readonly NoticeSide[]): boolean {
  return connection === "disconnected" || (connection === "connected" && Boolean(sides?.some((entry) => entry.state !== "connected")));
}
