import { useEffect, useMemo, useState } from "react";

import type { ImportItem } from "./generated/ImportItem";
import type { ImportResult } from "./generated/ImportResult";
import type { RunImportResponse } from "./generated/RunImportResponse";
import type { SessionImportItemsResponse } from "./generated/SessionImportItemsResponse";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { callSettings, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

const DETECT: SettingsMethod = { session: "session.import.detect", agent: "agent.import.detect", withAgent: true, withFolder: true };
const RUN: SettingsMethod = { session: "session.import.run", agent: "agent.import.run", withAgent: true, withFolder: true };

/** Names shown for an item before the rest are counted. */
const NAMES_SHOWN = 6;

/**
 * Codex's `/import`: what Codex found of the person's Claude Code setup --
 * instructions, skills, commands, subagents, hooks, MCP servers, recent chats
 * -- for them and for this project, each chosen or not, imported by Codex
 * into its own files, and what became of each. Claude Code's files are left
 * as they are. From Codex's page in Settings → Agent, the same for the
 * project chosen there (`agent.import.*`), or the home folder's alone.
 */
export function ImportSetupDialog(props: SettingsSourceProps & { onClose: () => void }) {
  const { onClose } = props;
  const source = useSettingsSource(props);
  const text = useUiText().setupImport;
  const dialogRef = useModalBehavior(true, onClose);
  const [items, setItems] = useState<ImportItem[]>();
  const [failure, setFailure] = useState<string>();
  const [chosen, setChosen] = useState<Set<number>>(new Set());
  const [importing, setImporting] = useState(false);
  const [results, setResults] = useState<ImportResult[]>();

  useEffect(() => {
    let live = true;
    callSettings<SessionImportItemsResponse>(source, DETECT)
      .then((reply) => { if (!live) return; setItems(reply.items); setChosen(new Set(reply.items.map((item) => item.index))); })
      .catch((cause) => { if (live) setFailure(text.failed(String(cause))); });
    return () => { live = false; };
  }, [source, text]);

  const groups = useMemo(() => {
    const byPlace = new Map<string, ImportItem[]>();
    for (const item of items ?? []) byPlace.set(item.project ?? "", [...(byPlace.get(item.project ?? "") ?? []), item]);
    return [...byPlace.entries()].sort(([left], [right]) => (left ? 1 : 0) - (right ? 1 : 0) || left.localeCompare(right));
  }, [items]);

  async function run() {
    if (importing || chosen.size === 0) return;
    setImporting(true);
    setFailure(undefined);
    try {
      const reply = await callSettings<RunImportResponse>(source, RUN, { items: [...chosen].sort((left, right) => left - right) });
      setResults(reply.results);
    } catch (cause) {
      setFailure(String(cause));
    } finally {
      setImporting(false);
    }
  }

  const toggle = (index: number) => setChosen((old) => {
    const next = new Set(old);
    if (next.has(index)) next.delete(index); else next.add(index);
    return next;
  });

  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="import-dialog-title" aria-modal="true" className="rewind-dialog memories-dialog setup-import-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="import-dialog-title">{text.title}</h2>
        {!results && <p className="rewind-note">{text.intro}</p>}
        {!items && !failure && <p className="rewind-note">{text.detecting}</p>}
        {items?.length === 0 && <p className="rewind-note">{text.none}</p>}
        {!results && groups.map(([place, entries]) => (
          <fieldset className="setup-import-group" disabled={importing} key={place}>
            <legend>{place ? text.project(place) : text.mine}</legend>
            {entries.map((item) => (
              <label className="memories-switch" key={item.index}>
                <input checked={chosen.has(item.index)} onChange={() => toggle(item.index)} type="checkbox" />
                <span>
                  <strong>{text.kinds[item.kind]}</strong>
                  {item.names.length > 0 && <small>{item.names.slice(0, NAMES_SHOWN).join(", ")}{item.names.length > NAMES_SHOWN ? ` ${text.more(item.names.length - NAMES_SHOWN)}` : ""}</small>}
                  <small className="setup-import-description">{item.description}</small>
                </span>
              </label>
            ))}
          </fieldset>
        ))}
        {results && <div className="setup-import-results" role="status">
          <p>{text.done}</p>
          <ul>{results.map((result) => (
            <li key={result.kind}>
              <strong>{text.kinds[result.kind]}</strong>
              {result.imported.length > 0 && <small>{text.imported(result.imported.map((entry) => entry.source ?? entry.target ?? "").filter(Boolean).join(", ") || String(result.imported.length))}</small>}
              {result.failed.map((failed, index) => <small className="setup-import-failure" key={index}>{text.failure(failed.source ?? "", failed.message)}</small>)}
            </li>
          ))}</ul>
        </div>}
        {failure && <p role="alert">{failure}</p>}
        <div className="rewind-actions">
          <button className="button ghost" disabled={importing} onClick={onClose} type="button">{results ? text.close : text.cancel}</button>
          {!results && items && items.length > 0 && <button className="button primary" disabled={importing || chosen.size === 0} onClick={() => void run()} type="button">{importing ? text.importing : text.importCount(chosen.size)}</button>}
        </div>
      </div>
    </div>
  );
}
