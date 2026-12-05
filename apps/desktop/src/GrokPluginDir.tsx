import { useState } from "react";

import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { pickWorkspacePath } from "./rpc";
import { validAgentWorkspacePath, workspaceDisplayName } from "./workspacePaths";

// Grok Build's plugin directory for a new conversation (`pluginDir` on
// `session.create`): a folder chosen is used only once a dialog has said what that
// trusts -- its skills, its hooks, which run commands as Grok uses tools, and
// its MCP servers, which start as programs. The choice is the next conversation's alone; the conversation
// keeps it as `plugin_dir`. Claude Code's is chosen the same way, beside it
// (`--plugin-dir`, 2.1.329: a plugin, or a folder of plugins).

/**
 * Choosing one: Windows' or WSL's folder dialog, then the dialog that says
 * what the folder is trusted with. The chooser sits in the panel beside Grok
 * Build in the Agent menu (start-only choices beside
 * the Agent, as Claude Code's agent is), which closes as the folder dialog
 * opens, so the trust dialog is its owner's to draw (`dialog`).
 */
export function usePluginDirPicker({ onChange, distro, agent = "grok" }: { onChange: (path: string | undefined) => void; distro?: string; agent?: "grok" | "claude" }) {
  const [pending, setPending] = useState<string>();
  const [picking, setPicking] = useState(false);
  const [failure, setFailure] = useState<string>();
  async function pick() {
    setFailure(undefined);
    setPicking(true);
    try {
      const picked = (await pickWorkspacePath(distro?.trim() || undefined))?.trim();
      if (picked && validAgentWorkspacePath(picked)) setPending(picked);
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setPicking(false);
    }
  }
  return {
    pick: () => void pick(),
    picking,
    failure,
    dialog: pending ? <PluginDirDialog agent={agent} onCancel={() => setPending(undefined)} onTrust={() => { onChange(pending); setPending(undefined); }} path={pending} /> : null,
  };
}

/** The folder's name for the panel's row and the Agent's button. */
export const pluginDirName = (path: string) => workspaceDisplayName(path);

function PluginDirDialog({ agent, path, onCancel, onTrust }: { agent: "grok" | "claude"; path: string; onCancel: () => void; onTrust: () => void }) {
  const uiText = useUiText();
  const text = uiText.pluginDir;
  const dialogRef = useModalBehavior(true, onCancel);
  return <div className="dialog-backdrop" role="presentation" onClick={onCancel}>
    <div aria-labelledby="plugin-dir-title" aria-modal="true" className="approval-dialog plugin-dir-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
      <span className="kicker">{agent === "claude" ? text.claude.kicker : text.kicker}</span>
      <h2 id="plugin-dir-title">{text.title(workspaceDisplayName(path))}</h2>
      <div className="plugin-dir-path">{path}</div>
      <p>{agent === "claude" ? text.claude.loads : text.loads}</p>
      <ul className="plugin-dir-loads">{agent === "claude"
        ? <><li>{text.claude.commands}</li><li>{text.claude.agents}</li><li>{text.claude.hooks}</li><li>{text.claude.mcp}</li></>
        : <><li>{text.skills}</li><li>{text.hooks}</li><li>{text.mcp}</li></>}</ul>
      <p>{text.trust}</p>
      <div className="approval-actions">
        <button className="button primary" onClick={onTrust} type="button">{text.confirm}</button>
        <button className="button ghost" onClick={onCancel} type="button">{uiText.common.cancel}</button>
      </div>
    </div>
  </div>;
}
