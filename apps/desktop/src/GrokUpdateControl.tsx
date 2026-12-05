import type { ReactNode } from "react";
import type { GrokUpdateControlState } from "./useGrokUpdate";
import { AgentUpdateView } from "./AgentUpdateView";
import { Icon } from "./Icon";
import { useUiText } from "./locale";

export function GrokUpdateControl({ update, identity, missing, fallback }: {
  update: GrokUpdateControlState;
  identity?: ReactNode;
  /** Grok Build is not on this computer yet, so this installs rather than updates it. */
  missing?: boolean;
  /** Windows' own way to install it, said when the service's route is refused. */
  fallback?: string;
}) {
  const text = useUiText();
  const copy = text.grokUpdate;
  const snapshot = update.snapshot;
  // A check that found it in place has a version; until then the page's own
  // reading decides the wording, as for the other Agents' components.
  const install = missing && !snapshot?.currentVersion;
  return <AgentUpdateView update={update} identity={identity} fallback={fallback} consequences={install ? copy.install : copy.consequences} wait={install ? text.agentUpdate.installWait : copy.wait} issues={copy.issues}
    checkLabel={install ? text.agentUpdate.installComponent : undefined} applyLabel={install ? text.agentUpdate.install : undefined} missing={install} offer={snapshot?.installation} location={snapshot?.installLocation}>
    {snapshot && snapshot.phase !== "idle" && snapshot.phase !== "checking" && <details className="agent-maintenance-details">
      <summary><Icon name="chevron" size={13} />{text.agentMaintenance.updateDetails}</summary>
      <div className="agent-maintenance-detail-body">
        <p>{copy.automatic}: <strong>{snapshot.automaticUpdates === undefined ? copy.unknown : snapshot.automaticUpdates ? copy.on : copy.off}</strong></p>
        <p>{copy.scope}</p>
        {snapshot.executablePath && <label>{copy.checkedPath}<input readOnly value={snapshot.executablePath} onFocus={(event) => event.currentTarget.select()} /></label>}
      </div>
    </details>}
  </AgentUpdateView>;
}
