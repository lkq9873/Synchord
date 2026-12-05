import { PhoneForms, type PhoneFormPersistence } from "../../../../packages/phone-client/forms";
import { pairedOrigin } from "../../../../packages/phone-client/nativePairing";
import { readComposerCommand, type PhoneCommand, type PhoneCommandCheckpoint } from "../../../../packages/phone-client/operations";
import { copyComposerDraft } from "./pickerRecovery";
import type { ComposerDraft } from "./photos";
import { shareOwner, type ShareOwner } from "./shares";
import { hasControlDraft, isControl, readControl, type ControlContext, type SavedControl } from "./controlRecovery";

export const COMPOSER_JOURNAL_LIMIT = 64 * 1024 * 1024;
const MAX_DRAFTS = 20;
export type JournalProblem = "storage" | "invalid" | "owner" | "limit";
export class JournalError extends Error { constructor(readonly reason: JournalProblem) { super(`Saved drafts: ${reason}`); } }
type SavedComposer = { sessionId: string; draft: ComposerDraft; intent?: PhoneCommandCheckpoint };
export type ComposerRecord = { version: 1 | 2 | 3; owner: ShareOwner; entries: SavedComposer[]; controls?: SavedControl[]; shares?: Array<{ receipt: string; sessionId: string }> };
export interface ComposerStore { load(): Promise<unknown>; save(record: ComposerRecord): Promise<void>; clear(): Promise<void> }
export type JournalView = { loaded: boolean; saving: boolean; problem?: JournalProblem };
type RestoreCommand = (record: PhoneCommandCheckpoint) => PhoneCommand<unknown>;
const isComposer = (key: string) => key.startsWith("send:");
const isDurable = (key: string) => isComposer(key) || isControl(key);
type DescribeControl = (key: string, intent?: PhoneCommandCheckpoint) => ControlContext | undefined;
const sameOwner = (a: ShareOwner, b: ShareOwner) => a.origin === b.origin && a.serverId === b.serverId && a.deviceId === b.deviceId;
const validId = (s: unknown): s is string => typeof s === "string" && !!s && s.length <= 512 && !/[\u0000-\u001f\u007f]/.test(s);

export function readComposerRecord(raw: unknown): ComposerRecord {
  const v = raw as Partial<ComposerRecord> | null, owner = v?.owner;
  if (!v || ![1, 2, 3].includes(v.version ?? 0) || !owner || !validId(owner.serverId) || !validId(owner.deviceId) || typeof owner.origin !== "string"
    || !Array.isArray(v.entries)) throw new JournalError("invalid");
  // A Tailscale address, or a relay's for a pairing through it.
  if (!pairedOrigin(owner.origin)) throw new JournalError("invalid");
  if (v.entries.length > MAX_DRAFTS) throw new JournalError("limit");
  const sessions = new Set<string>(), intents = new Set<string>();
  const entries = v.entries.map((entry) => {
    if (!entry || !validId(entry.sessionId) || sessions.has(entry.sessionId)) throw new JournalError("invalid");
    sessions.add(entry.sessionId);
    const draft = copyComposerDraft(entry.draft), intent = entry.intent ? readComposerCommand(entry.intent) : undefined;
    if (intent) {
      if ((JSON.parse(intent.encodedParams) as { sessionId: string }).sessionId !== entry.sessionId || intents.has(intent.id)) throw new JournalError("invalid");
      intents.add(intent.id);
    }
    return { sessionId: entry.sessionId, draft, ...(intent ? { intent } : {}) };
  });
  if (v.version === 1 && v.controls !== undefined) throw new JournalError("invalid");
  if (v.version !== 1 && !Array.isArray(v.controls)) throw new JournalError("invalid");
  if ((v.controls?.length ?? 0) > 100) throw new JournalError("limit");
  const keys = new Set<string>();
  const controls = (v.controls ?? []).map((raw) => {
    const entry = readControl(raw);
    if (keys.has(entry.key) || (entry.intent && intents.has(entry.intent.id))) throw new JournalError("invalid");
    keys.add(entry.key); if (entry.intent) intents.add(entry.intent.id);
    return entry;
  });
  if (v.version !== 3 && v.shares !== undefined) throw new JournalError("invalid");
  if (v.version === 3 && (!Array.isArray(v.shares) || v.shares.length > 100)) throw new JournalError("invalid");
  const receipts = new Set<string>();
  const shares = (v.shares ?? []).map((row) => {
    if (!row || !validId(row.receipt) || row.receipt.length > 128 || !validId(row.sessionId) || receipts.has(row.receipt)) throw new JournalError("invalid");
    receipts.add(row.receipt); return { receipt: row.receipt, sessionId: row.sessionId };
  });
  // Existing versions keep their path/key/AAD and immutable request bodies.
  const record: ComposerRecord = { version: 3, owner: shareOwner(owner), entries, controls, shares };
  if (new TextEncoder().encode(JSON.stringify(record)).length + 28 > COMPOSER_JOURNAL_LIMIT) throw new JournalError("limit");
  return record;
}

/** One journal owner above the connection. Serial ordering includes rebind and
 * forgetting, so stale saves/acknowledgements cannot overwrite a new pairing. */
export class ComposerJournal {
  private serial: Promise<unknown> = Promise.resolve();
  private active?: ComposerBinding;
  constructor(private readonly store: ComposerStore) {}
  queue<T>(work: () => Promise<T>): Promise<T> { const next = this.serial.then(work); this.serial = next.catch(() => undefined); return next; }
  binding(owner: ShareOwner, restore: RestoreCommand, describe?: DescribeControl): ComposerBinding { return new ComposerBinding(this, shareOwner(owner), restore, describe); }
  owns(binding: ComposerBinding): boolean { return this.active === binding; }
  activate(binding: ComposerBinding) {
    if (this.active === binding) return;
    // Capture a pending draft before replacing its connection/form owner.
    if (this.active) void this.active.flush().catch(() => undefined);
    this.active = binding;
  }
  load() { return this.store.load(); }
  save(record: ComposerRecord) { return this.store.save(record); }
  clear() { return this.store.clear(); }
  forget(): Promise<void> {
    this.active?.cancelPending(); this.active = undefined;
    return this.queue(() => this.store.clear());
  }
}

export class ComposerBinding implements PhoneFormPersistence {
  readonly forms = new PhoneForms(this);
  private view: JournalView = { loaded: false, saving: false };
  private listeners = new Set<() => void>();
  private loading?: Promise<void>;
  private timer?: ReturnType<typeof setTimeout>;
  private sequence = 0;
  private staged = new Map<string, unknown>();
  private contexts = new Map<string, ControlContext>();
  private shares = new Map<string, string>();
  private shareIntake = false;
  constructor(private readonly journal: ComposerJournal, readonly owner: ShareOwner, private readonly restoreCommand: RestoreCommand, private readonly describeControl?: DescribeControl) {}
  readonly snapshot = () => this.view;
  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private update(next: Partial<JournalView>) { this.view = { ...this.view, ...next }; for (const fn of this.listeners) fn(); }
  accepts = isDurable;
  context(key: string): ControlContext | undefined {
    const command = this.forms.state(key)?.command;
    const current = this.describeControl?.(key, command?.checkpoint());
    return current ? { ...this.contexts.get(key), ...current } : this.contexts.get(key);
  }
  private unavailable(): boolean { return !this.view.loaded || !this.journal.owns(this); }
  blocked(): boolean { return this.unavailable() || this.shareIntake; }
  initialize(): Promise<void> {
    if (this.view.loaded) return Promise.resolve();
    return this.loading ??= this.load().finally(() => { this.loading = undefined; });
  }
  private async load() {
    this.journal.activate(this);
    try {
      await this.journal.queue(async () => {
        const raw = await this.journal.load();
        if (!this.journal.owns(this)) return;
        if (raw != null) {
          const record = readComposerRecord(raw);
          if (!sameOwner(record.owner, this.owner)) throw new JournalError("owner");
          for (const share of record.shares ?? []) this.shares.set(share.receipt, share.sessionId);
          const entries = record.entries.map((entry) => ({ key: `send:${entry.sessionId}`, draft: entry.draft, command: entry.intent ? this.restoreCommand(entry.intent) : undefined }));
          const controls = (record.controls ?? []).map((entry) => ({ ...entry, command: entry.intent ? this.restoreCommand(entry.intent) : undefined }));
          for (const entry of controls) if (entry.context) this.contexts.set(entry.key, entry.context);
          for (const entry of [...entries, ...controls]) this.forms.restore(entry.key, entry.draft, entry.command);
        }
        this.update({ loaded: true, saving: false, problem: undefined });
      });
    } catch (cause) { if (this.journal.owns(this)) this.update({ problem: cause instanceof JournalError ? cause.reason : "invalid" }); }
  }
  cancelPending() { if (this.timer) clearTimeout(this.timer); this.timer = undefined; this.staged.clear(); ++this.sequence; this.update({ loaded: false, saving: false }); }
  changed(): void {
    if (this.blocked()) return;
    ++this.sequence; this.update({ saving: true });
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => { this.timer = undefined; void this.flush().catch(() => undefined); }, 200);
  }
  private record(): ComposerRecord {
    const entries: SavedComposer[] = [];
    const rows = this.forms.rows().filter((row) => isComposer(row.key));
    for (const key of this.staged.keys()) if (!rows.some((row) => row.key === key)) rows.push({ key });
    for (const row of rows) {
      const draft = copyComposerDraft(this.staged.get(row.key) ?? row.draft ?? { prompt: "", photos: [] }), command = row.state?.command;
      // Confirmed success consumes the draft before the UI can clear it. Failed
      // cleanup can only leave the original locked request id on disk.
      if (!this.staged.has(row.key) && command?.status === "completed" && (command.method === "turn.start" || (row.state?.result as { accepted?: boolean })?.accepted === true)) continue;
      const saved = !this.staged.has(row.key) && command && ["sending", "retryable", "unknown"].includes(command.status) ? command.checkpoint() : undefined;
      const intent = saved?.firstSentAt !== undefined ? readComposerCommand(saved) : undefined;
      if (draft.prompt || draft.photos.length || intent) entries.push({ sessionId: row.key.slice(5), draft, ...(intent ? { intent } : {}) });
    }
    const controls: SavedControl[] = [];
    for (const row of this.forms.rows().filter((row) => isControl(row.key))) {
      const command = row.state?.command;
      // All acknowledgements consume the submitted intent. A declined task
      // message keeps its unsent words for the user's next explicit decision.
      if (command?.status === "completed" && (command.method !== "task.message" || (row.state?.result as { accepted?: boolean })?.accepted === true)) continue;
      const saved = command && ["sending", "retryable", "unknown"].includes(command.status) ? command.checkpoint() : undefined;
      const intent = saved?.firstSentAt !== undefined ? saved : undefined;
      if (!intent && !hasControlDraft(row.draft)) continue;
      const context = this.context(row.key);
      const entry = readControl({ key: row.key, draft: row.draft, intent, context });
      if (entry.context) this.contexts.set(row.key, entry.context);
      controls.push(entry);
    }
    return readComposerRecord({ version: 3, owner: this.owner, entries, controls, shares: [...this.shares].map(([receipt, sessionId]) => ({ receipt, sessionId })) });
  }
  async flush(): Promise<void> {
    if (this.timer) clearTimeout(this.timer); this.timer = undefined;
    if (this.unavailable()) throw new JournalError("storage");
    const sequence = ++this.sequence;
    this.update({ saving: true });
    try {
      const record = this.record();
      await this.journal.queue(() => this.journal.save(record));
      if (this.journal.owns(this) && sequence === this.sequence) this.update({ saving: false, problem: undefined });
    } catch (cause) {
      const error = cause instanceof JournalError ? cause : new JournalError("storage");
      if (this.journal.owns(this) && sequence === this.sequence) this.update({ saving: false, problem: error.reason });
      throw error;
    }
  }
  async beforeDispatch(key: string, record: PhoneCommandCheckpoint): Promise<void> {
    if (!isDurable(key) || this.forms.state(key)?.command?.id !== record.id || this.blocked()) throw new JournalError("storage");
    await this.flush();
    if (this.blocked()) throw new JournalError("storage");
  }
  async stageDraft(key: string, draft: unknown): Promise<() => void> {
    if (!isComposer(key) || this.blocked() || this.forms.locked(key) || this.staged.has(key)) throw new JournalError("storage");
    // Hold the destination across the separate picker erase. An unrelated
    // form's completion/save must not write the old draft over this handoff.
    this.staged.set(key, copyComposerDraft(draft));
    const release = () => { this.staged.delete(key); if (!this.blocked()) void this.flush().catch(() => undefined); };
    try { await this.flush(); if (this.blocked()) throw new JournalError("storage"); return release; }
    catch (cause) { release(); throw cause; }
  }
  hasShare(receipt: string, sessionId: string): boolean { return this.shares.get(receipt) === sessionId; }
  async acceptShare(receipt: string, sessionId: string, next: () => ComposerDraft): Promise<void> {
    if (this.unavailable() || this.shareIntake) throw new JournalError("storage");
    if (this.shares.has(receipt)) {
      if (!this.hasShare(receipt, sessionId)) throw new JournalError("invalid");
      // Flush even on a repeated receipt: the previous save may have failed.
      await this.flush(); return;
    }
    const key = `send:${sessionId}`;
    if (!validId(receipt) || receipt.length > 128 || !validId(sessionId) || this.shares.size >= 100 || this.forms.locked(key) || this.staged.has(key)) throw new JournalError("storage");
    const draft = copyComposerDraft(next());
    this.shares.set(receipt, sessionId); this.forms.edit(key, draft);
    this.staged.set(key, draft); this.shareIntake = true;
    const revision = this.forms.snapshot();
    try { await this.flush(); if (this.unavailable()) throw new JournalError("storage"); }
    finally { this.shareIntake = false; this.staged.delete(key); this.update({ saving: this.view.saving }); if (revision !== this.forms.snapshot()) this.changed(); }
  }
  /** Called only with a loaded, durably saved inbox. Never evict an outstanding
   * receipt to make room: it may be all that prevents repeating a sent draft. */
  reconcileShares(receipts: readonly string[]): void {
    if (this.blocked()) return;
    const waiting = new Set(receipts); let changed = false;
    for (const receipt of this.shares.keys()) if (!waiting.has(receipt)) { this.shares.delete(receipt); changed = true; }
    if (changed) this.changed();
  }
  async afterAttempt(): Promise<void> { if (!this.blocked()) await this.flush().catch(() => undefined); }
  retry(): Promise<void> { return this.view.loaded ? this.flush() : this.initialize(); }
  async erase(): Promise<void> {
    if (!this.journal.owns(this) || this.shareIntake || this.staged.size || this.forms.rows().some((row) => isDurable(row.key) && row.state?.pending)) throw new JournalError("storage");
    this.cancelPending();
    try {
      // Pending share receipts survive an explicit draft erase. Otherwise an
      // interrupted handoff could later reintroduce an already sent message.
      await this.journal.queue(() => this.shares.size ? this.journal.save({ version: 3, owner: this.owner, entries: [], controls: [], shares: [...this.shares].map(([receipt, sessionId]) => ({ receipt, sessionId })) }) : this.journal.clear());
      if (!this.journal.owns(this)) return;
      for (const row of this.forms.rows().filter((row) => isDurable(row.key))) this.forms.reset(row.key, true);
      this.contexts.clear();
      this.update({ loaded: true, saving: false, problem: undefined });
    } catch { if (this.journal.owns(this)) this.update({ problem: "storage" }); throw new JournalError("storage"); }
  }
}
