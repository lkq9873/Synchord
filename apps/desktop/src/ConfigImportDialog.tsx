import { useEffect, useState } from "react";

import type { ClaudeImportPreview } from "./generated/ClaudeImportPreview";
import type { ClaudeImportRun } from "./generated/ClaudeImportRun";
import type { ClaudeImportSource } from "./generated/ClaudeImportSource";
import type { GrokImportItem } from "./generated/GrokImportItem";
import type { GrokImportPreview } from "./generated/GrokImportPreview";
import type { GrokImportRun } from "./generated/GrokImportRun";
import type { MuseImportPreview } from "./generated/MuseImportPreview";
import type { MuseImportRun } from "./generated/MuseImportRun";
import type { MuseImportSource } from "./generated/MuseImportSource";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { serviceMessage } from "./serviceText";
import { callSettings, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

/** Who brings whose settings in, and from where. */
export type ConfigImportAgent = "claude" | "muse" | "grok";

const SOURCES: Record<ConfigImportAgent, readonly string[]> = {
  claude: ["codex", "gemini", "cursor"] satisfies ClaudeImportSource[],
  muse: ["claude_code", "codex"] satisfies MuseImportSource[],
  // Grok Build's /import-claude reads Claude Code's user settings, and nothing else.
  grok: ["claude_code"],
};

/** Each Agent's preview and copy: Claude Code's run in the folder, Grok Build's and Muse Code's are the person's own files. */
const METHODS: Record<ConfigImportAgent, { preview: SettingsMethod; run: SettingsMethod }> = {
  claude: {
    preview: { session: "session.claudeImport.preview", agent: "agent.claudeImport.preview", withFolder: true },
    run: { session: "session.claudeImport.run", agent: "agent.claudeImport.run", withFolder: true },
  },
  grok: {
    preview: { session: "session.grokImport.preview", agent: "agent.grokImport.preview" },
    run: { session: "session.grokImport.run", agent: "agent.grokImport.run" },
  },
  muse: {
    preview: { session: "session.museImport.preview", agent: "agent.museImport.preview" },
    run: { session: "session.museImport.run", agent: "agent.museImport.run" },
  },
};

/** The argument typed after `/import`, where it names a source this Agent takes. */
export function importSource(agent: ConfigImportAgent, typed: string): string | undefined {
  const word = typed.trim().toLowerCase().replace(/[\s-]+/g, "_");
  const named = word === "claude" ? "claude_code" : word === "gemini_cli" ? "gemini" : word;
  return SOURCES[agent].includes(named) ? named : undefined;
}

type Preview =
  | { kind: "claude"; preview: ClaudeImportPreview }
  | { kind: "muse"; preview: MuseImportPreview }
  | { kind: "grok"; preview: GrokImportPreview };
type Result = { kind: "claude"; run: ClaudeImportRun } | { kind: "muse"; run: MuseImportRun } | { kind: "grok"; run: GrokImportRun };

/**
 * Another Agent's settings brought into this one, shown before anything is
 * written. Claude Code's `/import` lists what Claude Code itself would copy
 * (session.claudeImport.*); Muse Code has no import of its own, so Synchord
 * copies what it can use into Muse's own files (session.museImport.*); Grok
 * Build's `/import-claude` is a terminal page Synchord cannot drive, so
 * Synchord copies its documented pieces of Claude Code's user settings into
 * Grok Build's files (session.grokImport.*), naming each and never showing a
 * value. The list is the service's, said in full; the copy runs only once
 * confirmed, and what it did, or left as it was, is said after. From the
 * Agent's page in Settings → Agent, the same (`agent.*Import.*`), Claude
 * Code's in the project chosen there.
 */
export function ConfigImportDialog(props: SettingsSourceProps & {
  agent: ConfigImportAgent;
  agentName: string;
  initialSource?: string;
  onClose: () => void;
}) {
  const { agent, agentName, initialSource, onClose } = props;
  const where = useSettingsSource(props);
  const methods = METHODS[agent];
  const text = useUiText().configImport;
  const behaviors = useUiText().permissionRules.behaviors;
  const locale = useLocale();
  const dialogRef = useModalBehavior(true, onClose);
  // One place to import from is read at once: nothing waits for a choice there is none of.
  const [source, setSource] = useState<string | undefined>(initialSource ?? (SOURCES[agent].length === 1 ? SOURCES[agent][0] : undefined));
  const [preview, setPreview] = useState<Preview | "loading">();
  const [result, setResult] = useState<Result>();
  const [failure, setFailure] = useState<string>();
  const [busy, setBusy] = useState(false);
  const said = (cause: unknown) => serviceMessage(locale, cause instanceof Error ? cause.message : String(cause));

  useEffect(() => {
    if (!source) return;
    let live = true;
    setPreview("loading");
    setResult(undefined);
    setFailure(undefined);
    const asked = agent === "claude"
      ? callSettings<ClaudeImportPreview>(where, methods.preview, { source }).then((preview): Preview => ({ kind: "claude", preview }))
      : agent === "grok"
        ? callSettings<GrokImportPreview>(where, methods.preview).then((preview): Preview => ({ kind: "grok", preview }))
        : callSettings<MuseImportPreview>(where, methods.preview, { source }).then((preview): Preview => ({ kind: "muse", preview }));
    asked.then((answer) => { if (live) setPreview(answer); }, (cause) => { if (live) { setPreview(undefined); setFailure(said(cause)); } });
    return () => { live = false; };
    // `said` reads the locale only.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent, where, source]);

  const shown = preview === "loading" ? undefined : preview;
  const importable = shown?.kind === "claude" ? Boolean(shown.preview.confirmation) : shown ? !shown.preview.empty : false;

  async function confirm() {
    if (busy || !shown || !source || !importable) return;
    setBusy(true);
    setFailure(undefined);
    try {
      if (shown.kind === "claude") {
        const run = await callSettings<ClaudeImportRun>(where, methods.run, { source, confirmation: shown.preview.confirmation, confirmed: true });
        setResult({ kind: "claude", run });
      } else if (shown.kind === "grok") {
        const run = await callSettings<GrokImportRun>(where, methods.run, { confirmed: true });
        setResult({ kind: "grok", run });
      } else {
        const run = await callSettings<MuseImportRun>(where, methods.run, { source, confirmed: true });
        setResult({ kind: "muse", run });
      }
    } catch (cause) {
      setFailure(said(cause));
    } finally {
      setBusy(false);
    }
  }

  /** A Grok item by its kind, a permission rule with what it does said apart from the rule. */
  const grokItem = (item: GrokImportItem) => {
    const rule = item.kind === "permission" ? /^(allow|deny|ask) (.+)$/s.exec(item.name) : null;
    const kind = text.grokKinds[item.kind] ?? item.kind;
    return rule
      ? <><strong>{kind} · {behaviors[rule[1] as keyof typeof behaviors]}</strong> <code>{rule[2]}</code></>
      : <><strong>{kind}</strong> <code>{item.name}</code></>;
  };

  return (
    <div className="dialog-backdrop" role="presentation" onClick={() => { if (!busy) onClose(); }}>
      <div aria-labelledby="config-import-title" aria-modal="true" className="rewind-dialog memories-dialog setup-import-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="config-import-title">{text.title(agentName)}</h2>
        {!result && <p className="rewind-note">{agent === "claude" ? text.introClaude : agent === "grok" ? text.introGrok : text.introMuse}</p>}
        {!result && <div aria-label={text.from} className="config-import-sources" role="radiogroup">
          {SOURCES[agent].map((each) => <label key={each}>
            <input checked={source === each} disabled={busy} name="config-import-source" onChange={() => setSource(each)} type="radio" />
            <span>{text.sources[each as keyof typeof text.sources]}</span>
          </label>)}
        </div>}
        {preview === "loading" && <p className="rewind-note">{text.reading}</p>}
        {!result && shown?.kind === "claude" && <pre className="config-import-text">{shown.preview.text}</pre>}
        {!result && shown?.kind === "muse" && <>
          <p>{serviceMessage(locale, shown.preview.message)}</p>
          {shown.preview.items.length > 0 && <ul className="rewind-files">
            {shown.preview.items.map((item) => <li key={`${item.kind}:${item.name}`}><strong>{text.kinds[item.kind as keyof typeof text.kinds] ?? item.kind}</strong> <code>{item.name}</code></li>)}
            {shown.preview.itemsOmitted > 0 && <li>{text.omitted(shown.preview.itemsOmitted)}</li>}
          </ul>}
          {shown.preview.warnings.map((warning) => <p className="rewind-note" key={warning}>{serviceMessage(locale, warning)}</p>)}
          <p className="rewind-note">{serviceMessage(locale, shown.preview.note)}</p>
        </>}
        {!result && shown?.kind === "grok" && <>
          <p>{serviceMessage(locale, shown.preview.message)}</p>
          {shown.preview.items.length > 0 && <ul className="rewind-files">
            {shown.preview.items.map((item) => <li key={`${item.kind}:${item.name}`}>{grokItem(item)}</li>)}
          </ul>}
          {!shown.preview.empty && <p className="rewind-note">{text.grokWhere}</p>}
          {shown.preview.warnings.map((warning) => <p className="rewind-note" key={warning}>{serviceMessage(locale, warning)}</p>)}
          <p className="rewind-note">{serviceMessage(locale, shown.preview.note)}</p>
        </>}
        {shown && !importable && !result && <p className="rewind-note">{text.nothing}</p>}
        {result?.kind === "claude" && <div role="status"><pre className="config-import-text">{result.run.text}</pre></div>}
        {result?.kind === "muse" && <div role="status">
          <p>{serviceMessage(locale, result.run.message)}</p>
          {result.run.skipped.length > 0 && <><p>{text.skipped}</p><ul className="rewind-files">{result.run.skipped.map((each) => <li key={each}>{serviceMessage(locale, each)}</li>)}</ul></>}
        </div>}
        {/* What was written is said from what the copy reports it wrote, file by file. */}
        {result?.kind === "grok" && <div role="status">
          {result.run.wroteConfig || result.run.wroteHooks ? <>
            {result.run.wroteConfig && <p>{text.grokWroteConfig}</p>}
            {result.run.wroteHooks && <p>{text.grokWroteHooks}</p>}
            <p className="rewind-note">{text.grokNextStart}</p>
          </> : <p>{serviceMessage(locale, result.run.message)}</p>}
          {result.run.skipped.length > 0 && <><p>{text.notImported}</p><ul className="rewind-files">{result.run.skipped.map((each) => <li key={each}>{serviceMessage(locale, each)}</li>)}</ul></>}
        </div>}
        {failure && <p role="alert">{failure}</p>}
        <div className="rewind-actions">
          <button className="button ghost" disabled={busy} onClick={onClose} type="button">{result ? text.close : text.cancel}</button>
          {!result && <button className="button primary" disabled={busy || !importable} onClick={() => void confirm()} type="button">{busy ? text.working : text.confirm}</button>}
        </div>
      </div>
    </div>
  );
}
