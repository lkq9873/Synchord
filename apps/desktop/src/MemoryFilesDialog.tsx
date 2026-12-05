import { useCallback, useEffect, useMemo, useState } from "react";

import { agentMemoryStatus, extensionRefusal } from "./agentdText";
import type { AgentMemoryFiles } from "./generated/AgentMemoryFiles";
import type { MemoryEntry } from "./generated/MemoryEntry";
import type { MemoryFile } from "./generated/MemoryFile";
import type { MemoryFileContent } from "./generated/MemoryFileContent";
import type { SessionMemoryFiles } from "./generated/SessionMemoryFiles";
import { serviceMessage } from "./serviceText";
import { useLocale, useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { rpcFailure } from "./reviewPresentation";
import { callAgentd } from "./rpc";
import { callSettings, inConversation, useSettingsSource, type SettingsMethod, type SettingsSourceProps } from "./settingsSource";

/** agentd's code for a file that changed after it was read: nothing saved. */
export const MEMORY_FILE_CHANGED = -32009;
const READ: SettingsMethod = { session: "session.memoryFiles.read", agent: "agent.memoryFiles.read", withAgent: true, withFolder: true };
const READ_FILE: SettingsMethod = { session: "session.memoryFiles.readFile", agent: "agent.memoryFiles.readFile", withAgent: true, withFolder: true };
const WRITE_FILE: SettingsMethod = { session: "session.memoryFiles.writeFile", agent: "agent.memoryFiles.writeFile", withAgent: true, withFolder: true };
const AUTO_MEMORY: SettingsMethod = { session: "session.memoryFiles.setAutoMemory", agent: "agent.memoryFiles.setAutoMemory", withAgent: true, withFolder: true };
/** A conversation's listing, or the folder's from the Agent's page, which may say why its notes are not there. */
type Listing = Omit<SessionMemoryFiles, "sessionId"> & Pick<AgentMemoryFiles, "notesUnavailable">;
/** The files people look for first, then the rest in Claude Code's order. */
const KIND_ORDER: Record<MemoryFile["kind"], number> = { user: 0, project: 1, local: 2, other: 3 };

type Opened = { title: string; file: MemoryFileContent; draft: string };

/**
 * `/memory` for Claude Code: the instruction files it reads for this
 * conversation -- the person's own `CLAUDE.md`, the project's, the local one,
 * and any other it loads -- and the notes its auto memory keeps, each opened
 * and edited in place; and auto memory switched as Claude Code's own switch
 * does it. Grok Build's is the same dialog: its `AGENTS.md` files and rules,
 * and its experimental memory, switched for the conversation.
 *
 * Claude Code lists them itself (agentd asks the running Agent), so the
 * dialog shows what it actually reads, files not yet written included. A file
 * is saved only over what was opened: Claude Code's own memory may write a
 * note meanwhile, and that is never overwritten unseen. Grok Build forgets
 * one note of its own (`session.memoryFiles.deleteNote`, 1.0.89's
 * `_x.ai/memory/forget`); its indexes and `MEMORY.md` are left to editing.
 *
 * From the Agent's page in Settings → Agent, the same for the project chosen
 * there (`agent.memoryFiles.*`). Grok Build lists its notes only for one of
 * its conversations, so there it says so in their place, and its memory,
 * which each conversation switches for itself, is not switched.
 */
export function MemoryFilesDialog(props: SettingsSourceProps & {
  agentId?: string;
  agentName: string;
  onClose: () => void;
}) {
  const { agentId, agentName, onClose } = props;
  const source = useSettingsSource(props);
  const text = useUiText().memoryFiles;
  const locale = useLocale();
  // Grok Build's memory is its own: experimental, switched per conversation.
  const words = agentId === "grok" ? text.grok : text;
  const autoMemoryHint = agentId === "grok" && !inConversation(source) ? text.grok.autoMemoryHintPage : words.autoMemoryHint;
  const [listing, setListing] = useState<Listing>();
  const [readFailure, setReadFailure] = useState<string>();
  const [failure, setFailure] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [opened, setOpened] = useState<Opened>();
  const [changed, setChanged] = useState(false);
  const [saved, setSaved] = useState(false);
  const [discarding, setDiscarding] = useState<"back" | "close">();
  const dirty = Boolean(opened && opened.draft !== opened.file.content);
  // Escape and the backdrop never lose an edit unasked.
  const requestClose = () => { if (dirty) setDiscarding("close"); else onClose(); };
  const dialogRef = useModalBehavior(true, requestClose, opened ? `file:${opened.file.path}` : "list");
  const when = useMemo(() => new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }), [locale]);
  const said = (cause: unknown) => {
    const { code, message } = rpcFailure(cause instanceof Error ? cause.message : String(cause));
    return { code, message: extensionRefusal(locale, message) ?? message };
  };

  const read = useCallback(async () => {
    try {
      setListing(await callSettings<Listing>(source, READ));
      setReadFailure(undefined);
    } catch (cause) {
      setReadFailure(said(cause).message);
    }
  }, [source]);
  useEffect(() => { void read(); }, [read]);

  async function open(title: string, path: string) {
    if (busy) return;
    setBusy(true);
    setFailure(undefined);
    try {
      const file = await callSettings<MemoryFileContent>(source, READ_FILE, { path });
      setOpened({ title, file, draft: file.content });
      setChanged(false);
      setSaved(false);
    } catch (cause) {
      setFailure(said(cause).message);
    } finally {
      setBusy(false);
    }
  }

  async function save() {
    if (!opened || busy) return;
    setBusy(true);
    setFailure(undefined);
    setSaved(false);
    try {
      const file = await callSettings<MemoryFileContent>(source, WRITE_FILE, {
        path: opened.file.path, content: opened.draft, expectedVersion: opened.file.version,
      });
      setOpened({ ...opened, file, draft: file.content });
      setSaved(true);
    } catch (cause) {
      const { code, message } = said(cause);
      if (code === MEMORY_FILE_CHANGED) setChanged(true);
      else setFailure(message);
    } finally {
      setBusy(false);
    }
  }

  async function reload() {
    if (!opened) return;
    await open(opened.title, opened.file.path);
  }

  async function forget(entry: MemoryEntry) {
    // A note is forgotten in the conversation that listed it; the page lists none.
    if (busy || !inConversation(source)) return;
    setBusy(true);
    setFailure(undefined);
    try {
      setListing(await callAgentd<Listing>("session.memoryFiles.deleteNote", { sessionId: source.sessionId, path: entry.path }));
    } catch (cause) {
      setFailure(said(cause).message);
    } finally {
      setBusy(false);
    }
  }

  async function switchAutoMemory(enabled: boolean) {
    if (busy) return;
    setBusy(true);
    setFailure(undefined);
    try {
      setListing(await callSettings<Listing>(source, AUTO_MEMORY, { enabled }));
    } catch (cause) {
      setFailure(said(cause).message);
    } finally {
      setBusy(false);
    }
  }

  function leave(then: "back" | "close") {
    setDiscarding(undefined);
    if (then === "close") { onClose(); return; }
    setOpened(undefined);
    setFailure(undefined);
    setChanged(false);
    // Saving may have created a file, or the Agent written a note.
    void read();
  }

  const fileTitle = (file: MemoryFile) => file.kind === "other" ? file.label : text.kinds[file.kind];
  const fileRow = (file: MemoryFile) => <li key={file.path}>
    <button className="memory-files-row" disabled={busy} onClick={() => void open(fileTitle(file), file.path)} type="button">
      <span className="memory-files-name">
        <strong>{fileTitle(file)}</strong>
        {!file.exists && <em className="memory-files-tag">{text.notCreated}</em>}
        {file.imported && <em className="memory-files-tag">{text.imported}</em>}
      </span>
      <code title={file.path}>{file.path}</code>
    </button>
  </li>;
  // Grok Build forgets a note; never its indexes or MEMORY.md, which are edited.
  const forgettable = (entry: MemoryEntry) => agentId === "grok" && inConversation(source) && !entry.index && !/(^|\/)MEMORY\.md$/i.test(entry.path) && entry.name !== "MEMORY.md";
  const noteRow = (entry: MemoryEntry) => <li className={forgettable(entry) ? "memory-files-note" : undefined} key={entry.path}>
    <button className="memory-files-row" disabled={busy} onClick={() => void open(entry.name, entry.path)} type="button">
      <span className="memory-files-name">
        <strong>{entry.name}</strong>
        {entry.noteType && <em className="memory-files-tag">{text.noteTypes[entry.noteType] ?? entry.noteType}</em>}
      </span>
      <small>{entry.index ? text.index : entry.description}</small>
      {entry.modifiedAtUnixMs !== undefined && entry.modifiedAtUnixMs > 0 && <small className="memory-files-when">{text.modified(when.format(entry.modifiedAtUnixMs))}</small>}
    </button>
    {forgettable(entry) && <button aria-label={text.forget(entry.name)} className="button ghost compact memory-files-forget" disabled={busy} onClick={() => void forget(entry)} title={text.forget(entry.name)} type="button">×</button>}
  </li>;

  const discardPrompt = discarding && <div className="memory-files-discard" role="alertdialog" aria-label={text.discardTitle}>
    <p>{text.discardTitle}</p>
    <button className="button ghost" onClick={() => setDiscarding(undefined)} type="button">{text.keepEditing}</button>
    <button className="button danger" onClick={() => leave(discarding)} type="button">{text.discard}</button>
  </div>;

  return (
    <div className="dialog-backdrop" role="presentation" onClick={requestClose}>
      <div aria-labelledby="memory-files-title" aria-modal="true" className="rewind-dialog memory-files-dialog" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        {opened ? <>
          <h2 id="memory-files-title">{opened.title}</h2>
          <code className="memory-files-path" title={opened.file.path}>{opened.file.path}</code>
          {!opened.file.exists && <p className="rewind-note">{text.newFile}</p>}
          <textarea aria-label={text.contents(opened.title)} className="memory-files-editor" disabled={busy} onChange={(event) => { setOpened({ ...opened, draft: event.target.value }); setSaved(false); }} spellCheck={false} value={opened.draft} />
          {changed && <p className="memory-files-error" role="alert">{text.changed} <button className="text-button" disabled={busy} onClick={() => void reload()} type="button">{text.reload}</button></p>}
          {failure && <p className="memory-files-error" role="alert">{failure}</p>}
          {saved && !dirty && <p className="rewind-note" role="status">{text.saved}</p>}
          {discardPrompt}
          <div className="rewind-actions">
            <button className="button ghost" disabled={busy} onClick={() => { if (dirty) setDiscarding("back"); else leave("back"); }} type="button">{text.back}</button>
            <button className="button primary" disabled={busy || !dirty} onClick={() => void save()} type="button">{busy ? text.saving : text.save}</button>
          </div>
        </> : <>
          <h2 id="memory-files-title">{text.title(agentName)}</h2>
          <p className="rewind-note">{words.intro}</p>
          {!listing && !readFailure && <p className="rewind-note" role="status">{text.loading}</p>}
          {readFailure && <p role="alert">{text.failed(readFailure)}</p>}
          {failure && <p className="memory-files-error" role="alert">{failure}</p>}
          {listing && <>
            <section aria-label={text.instructions} className="memory-files-section">
              <h3>{text.instructions}</h3>
              <ul className="memory-files-list">{[...listing.files].sort((left, right) => KIND_ORDER[left.kind] - KIND_ORDER[right.kind]).map(fileRow)}</ul>
              {/* Muse Code reading another Agent's personal rules as the person's until its own AGENTS.md exists (review round 14's F5). */}
              {listing.foreignUserRulesNote && <p className="rewind-note" role="note">{serviceMessage(locale, listing.foreignUserRulesNote)}</p>}
            </section>
            {/* Muse Code keeps no auto memory and does not say which files it loaded: said so, nothing to switch. */}
            {agentId === "muse" && listing.autoMemory.status && <p className="rewind-note" role="note">{agentMemoryStatus(locale, listing.autoMemory.status)}</p>}
            {agentId !== "muse" && <section aria-label={words.autoMemory} className="memory-files-section">
              <label className="memories-switch">
                <input checked={listing.autoMemory.enabled} disabled={busy || !listing.autoMemory.toggleable} onChange={(event) => void switchAutoMemory(event.target.checked)} type="checkbox" />
                <span><strong>{words.autoMemory}</strong><small>{autoMemoryHint}</small></span>
              </label>
              {!listing.autoMemory.toggleable && <p className="permission-rules-note" role="note">{text.overruled(agentMemoryStatus(locale, listing.autoMemory.status))}</p>}
              {/* On, Grok Build says what its memory does now: capturing, and tidying while idle. */}
              {agentId === "grok" && listing.autoMemory.toggleable && listing.autoMemory.enabled && listing.autoMemory.status && <p className="rewind-note" role="status">{agentMemoryStatus(locale, listing.autoMemory.status)}</p>}
              {listing.autoMemory.enabled && <>
                <h3>{text.notes}</h3>
                {/* Grok Build's notes, which only one of its conversations lists, from its page. */}
                {listing.notesUnavailable
                  ? <p className="rewind-note" role="note">{serviceMessage(locale, listing.notesUnavailable)}</p>
                  : listing.memories.length === 0
                    ? <p className="permission-rules-empty">{text.noNotes}</p>
                    : <ul className="memory-files-list">{listing.memories.map(noteRow)}</ul>}
                {listing.memoryFolder && <small className="memory-files-folder"><code title={listing.memoryFolder}>{listing.memoryFolder}</code></small>}
              </>}
            </section>}
          </>}
          <div className="rewind-actions">
            <button className="button primary" onClick={onClose} type="button">{text.close}</button>
          </div>
        </>}
      </div>
    </div>
  );
}
