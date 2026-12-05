import { useId, useState, type FormEvent } from "react";

import { useUiText } from "./locale";

/** A plugin from a folder the person names (Antigravity's CLI installs one
 * from a folder with its `plugin.json`). Asked about in place first, saying
 * what a plugin can run, as a catalog install is. */
export function PluginFolderInstall({ busy, pending, onInstall }: {
  busy: boolean;
  pending: boolean;
  onInstall: (folder: string) => Promise<boolean>;
}) {
  const copy = useUiText().toolsExtensions;
  const text = copy.plugins;
  const id = useId();
  const [folder, setFolder] = useState("");
  const [asking, setAsking] = useState(false);
  const [invalid, setInvalid] = useState(false);
  const value = folder.trim();
  function ask(event: FormEvent) {
    event.preventDefault();
    if (!value.startsWith("/")) { setInvalid(true); return; }
    setAsking(true);
  }
  async function install() {
    setAsking(false);
    if (await onInstall(value)) setFolder("");
  }
  return <form className="plugin-folder" aria-label={text.fromFolder} onSubmit={ask} noValidate>
    <label htmlFor={`${id}-folder`}>{text.fromFolder}</label>
    <div className="plugin-folder-row">
      <input id={`${id}-folder`} value={folder} onChange={(event) => { setFolder(event.target.value); setInvalid(false); setAsking(false); }} placeholder="/home/you/my-plugin" spellCheck={false} autoComplete="off" />
      <button className="button secondary compact" type="submit" disabled={busy || asking}>{copy.actions.install}</button>
    </div>
    {invalid && <p className="mcp-add-error" role="alert">{text.folderHint}</p>}
    {asking && <div className="plugin-install-confirm" role="group" aria-label={`${copy.actions.install} ${value}`}>
      <p>{text.trust}</p>
      <div className="extension-management-actions">
        <button className="button primary compact" type="button" disabled={busy} onClick={() => void install()}>{copy.actions.install}</button>
        <button className="button ghost compact" type="button" onClick={() => setAsking(false)}>{copy.mcpAdd.cancel}</button>
      </div>
    </div>}
    {pending && <span role="status">{copy.applying}</span>}
  </form>;
}
