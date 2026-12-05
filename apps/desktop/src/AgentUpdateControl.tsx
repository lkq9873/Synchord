import type { ReactNode } from "react";
import type { AgentUpdateControlState } from "./useAgentUpdate";
import { AgentUpdateView } from "./AgentUpdateView";
import { useUiText } from "./locale";

export function AgentUpdateControl({ update, identity, missing, fallback }: {
  update: AgentUpdateControlState;
  identity?: ReactNode;
  /** The component is not on this computer yet, so this installs rather than updates it. */
  missing?: boolean;
  /** Windows' own way to install it, said when the service's route is refused. */
  fallback?: string;
}) {
  const text = useUiText();
  const target = update.snapshot?.target;
  const server = target === "antigravity_server";
  // A check that found the component in place has a version; until then the
  // page's own reading of it decides the wording.
  const install = missing && !update.snapshot?.currentVersion;
  // In place already, the server is upgraded beside itself: nothing running
  // is replaced, and its next start takes the new one (Codex's slice, 2.22.0).
  // The vendor's official script puts a missing Codex or Claude Code in
  // place; the check names it and what it needs that is absent.
  const offer = update.snapshot?.installation;
  // Codex on Windows is installed and updated with npm, as OpenAI publishes it (`requiresNode`).
  const npm = Boolean(offer?.requiresNode);
  const consequences = server ? (install ? text.agentUpdate.antigravityServer : text.agentUpdate.antigravityServerUpgrade)
    : install && offer ? (npm ? text.agentUpdate.npmInstall : text.agentUpdate.nativeInstall)
    : npm ? text.agentUpdate.npmUpdate
    : target === "muse_cli" ? text.agentUpdate.native : text.agentUpdate.managed;
  return <AgentUpdateView update={update} identity={identity} consequences={consequences}
    checkLabel={install ? text.agentUpdate.installComponent : undefined} applyLabel={install ? text.agentUpdate.install : undefined}
    missing={install} offer={offer} location={update.snapshot?.installLocation} fallback={fallback}
    wait={install && offer ? text.agentUpdate.installWait : text.agentUpdate.wait} checkingLabel={text.agentUpdate.checking} issues={{ ...text.grokUpdate.issues, ...text.agentUpdate.issues }} />;
}
