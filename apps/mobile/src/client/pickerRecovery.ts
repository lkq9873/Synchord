import type { PhoneForms } from "../../../../packages/phone-client/forms";
import { imageByteCount, phoneImages } from "../../../../packages/phone-client/images";
import { pairedOrigin } from "../../../../packages/phone-client/nativePairing";
import type { ComposerDraft, PickedPhoto } from "./photos";
import { shareOwner, type ShareOwner } from "./shares";

export const RECOVERY_LIMIT = 12 * 1024 * 1024;
const MAX_AGE = 24 * 60 * 60 * 1000;
export type PickerCheckpoint = { version: 1; id: string; owner: ShareOwner; sessionId: string; created: number; phase: "picking" | "ready"; draft: ComposerDraft };
export type RecoveryProblem = "storage" | "invalid" | "images" | "photo" | "owner" | "locked" | "changed" | "busy";
export class RecoveryError extends Error { constructor(readonly reason: RecoveryProblem) { super(`Picture recovery: ${reason}`); } }
export interface PickerStore { load(): Promise<unknown>; save(record: PickerCheckpoint): Promise<void>; clear(): Promise<void> }
export type RecoveryView = { loaded: boolean; busy: boolean; record?: PickerCheckpoint; recovered: boolean; problem?: RecoveryProblem };

/** Validate decrypted content too; no token, source path, or RPC is persisted. */
export function readCheckpoint(value: unknown, now = Date.now()): PickerCheckpoint {
  const v = value as Partial<PickerCheckpoint> | null;
  const validString = (s: unknown) => typeof s === "string" && s.length > 0 && s.length <= 512 && !/[\u0000-\u001f\u007f]/.test(s);
  if (!v || v.version !== 1 || !validString(v.id) || !validString(v.sessionId) || !Number.isSafeInteger(v.created)
    || now < v.created! || now - v.created! > MAX_AGE || !["picking", "ready"].includes(v.phase ?? "")) throw new RecoveryError("invalid");
  const owner = v.owner;
  if (!owner || !validString(owner.serverId) || !validString(owner.deviceId) || typeof owner.origin !== "string") throw new RecoveryError("invalid");
  if (!pairedOrigin(owner.origin)) throw new RecoveryError("invalid");
  const draft = copyComposerDraft(v.draft);
  return { version: 1, id: v.id!, owner: shareOwner(owner), sessionId: v.sessionId!, created: v.created!, phase: v.phase!, draft };
}
export function copyComposerDraft(value: unknown): ComposerDraft {
  const d = value as Partial<ComposerDraft> | null;
  if (!d || typeof d.prompt !== "string" || /\u0000|[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(d.prompt)
    || new TextEncoder().encode(d.prompt).length > 32768 || !Array.isArray(d.photos)) throw new RecoveryError("invalid");
  let attachments: ReturnType<typeof phoneImages>;
  try { attachments = phoneImages(d.photos.map((p) => p?.attachment)); }
  catch { throw new RecoveryError("images"); }
  const ids = new Set<string>();
  const photos = d.photos.map((p, i) => {
    if (!p || typeof p.id !== "string" || !p.id || p.id.length > 128 || ids.has(p.id) || !Number.isSafeInteger(p.bytes)
      || p.bytes !== imageByteCount(attachments[i].data_base64)) throw new RecoveryError("invalid");
    ids.add(p.id); return { id: p.id, bytes: p.bytes, attachment: attachments[i] };
  });
  return { prompt: d.prompt, photos };
}
function sameOwner(a: ShareOwner, b: ShareOwner) { return a.origin === b.origin && a.serverId === b.serverId && a.deviceId === b.deviceId; }
function merged(current: ComposerDraft, saved: ComposerDraft): ComposerDraft {
  const photos = [...current.photos];
  for (const p of saved.photos) {
    const existing = photos.find((item) => item.id === p.id);
    if (existing && JSON.stringify(existing) !== JSON.stringify(p)) throw new RecoveryError("changed");
    if (!existing) photos.push(p);
  }
  return copyComposerDraft({ prompt: current.prompt === saved.prompt || !saved.prompt ? current.prompt : current.prompt ? `${current.prompt}\n\n${saved.prompt}` : saved.prompt, photos });
}

/** One persisted, unsent picker operation. Clearing its checkpoint precedes
 * any draft handoff; an old photo can never become an automatic RPC/retry. */
export class PickerRecovery {
  private view: RecoveryView = { loaded: false, busy: false, recovered: false };
  private readonly listeners = new Set<() => void>();
  private loading?: Promise<void>;
  private clearing?: Promise<void>;
  private localPicker = false;
  private epoch = 0;
  constructor(private readonly store: PickerStore,
    private readonly pendingPhoto: () => Promise<PickedPhoto | undefined>,
    private readonly uuid: () => string, private readonly now = Date.now) {}
  readonly snapshot = () => this.view;
  readonly subscribe = (fn: () => void) => { this.listeners.add(fn); return () => { this.listeners.delete(fn); }; };
  private update(next: Partial<RecoveryView>) { this.view = { ...this.view, ...next }; for (const fn of this.listeners) fn(); }
  blocks(sessionId: string): boolean {
    // Until encrypted storage is read, the old draft's session is unknown.
    // An unreadable checkpoint also requires an explicit erase first.
    return !this.view.loaded || this.view.busy || (!!this.view.problem && !this.view.record) || this.view.record?.sessionId === sessionId;
  }
  initialize(): Promise<void> { return this.loading ??= this.load(); }
  private async load() {
    const epoch = this.epoch;
    try {
      const raw = await this.store.load();
      if (epoch !== this.epoch) return;
      this.update({ loaded: true, record: raw == null ? undefined : readCheckpoint(raw, this.now()), recovered: raw != null });
      await this.resume();
    } catch (cause) { if (epoch === this.epoch) this.update({ loaded: true, recovered: true, problem: cause instanceof RecoveryError ? cause.reason : "storage" }); }
  }
  async resume(): Promise<void> {
    if (!this.view.loaded || this.view.busy || this.localPicker || this.view.problem === "storage") return;
    const epoch = this.epoch, record = this.view.record;
    if (record?.phase === "ready") return;
    this.update({ busy: true });
    try {
      // Claim SDK results only when no live JS picker owns its promise. Orphan
      // results are drained without guessing a session or current pairing.
      const photo = await this.pendingPhoto();
      if (epoch !== this.epoch || !record || !photo || this.view.record?.id !== record.id) return;
      const next = readCheckpoint({ ...record, phase: "ready", draft: merged(record.draft, { prompt: "", photos: [photo] }) }, this.now());
      this.update({ record: next, recovered: true });
      try { await this.store.save(next); } catch { throw new RecoveryError("storage"); }
      if (epoch === this.epoch) this.update({ record: next, recovered: true, problem: undefined });
    } catch (cause) { if (epoch === this.epoch) this.update({ problem: cause instanceof RecoveryError ? cause.reason : "photo", recovered: !!record }); }
    finally { if (epoch === this.epoch) this.update({ busy: false }); }
  }
  async begin(owner: ShareOwner, sessionId: string, draft: ComposerDraft): Promise<string> {
    if (!this.view.loaded || this.view.busy || this.view.record || this.view.problem || this.localPicker) throw new RecoveryError("busy");
    const epoch = this.epoch;
    const record = readCheckpoint({ version: 1, id: this.uuid(), owner: shareOwner(owner), sessionId, created: this.now(), phase: "picking", draft }, this.now());
    this.update({ busy: true, record });
    try {
      // A discarded SDK fallback is not a result from the new selection.
      await this.pendingPhoto();
      if (epoch !== this.epoch) throw new RecoveryError("changed");
      await this.store.save(record);
      if (epoch !== this.epoch) throw new RecoveryError("changed");
      this.localPicker = true; this.update({ record, recovered: false, problem: undefined }); return record.id;
    } catch (cause) { if (epoch === this.epoch) this.update({ recovered: true, problem: cause instanceof RecoveryError ? cause.reason : "storage" }); throw cause instanceof RecoveryError ? cause : new RecoveryError("storage"); }
    finally { if (epoch === this.epoch) this.update({ busy: false }); }
  }
  async finish(id: string, photo: PickedPhoto | undefined, draft: ComposerDraft): Promise<void> {
    const record = this.view.record, epoch = this.epoch;
    if (!record || record.id !== id) return;
    this.update({ busy: true });
    try {
      const next = readCheckpoint({ ...record, phase: "ready", draft: merged(draft, { prompt: "", photos: photo ? [photo] : [] }) }, this.now());
      this.update({ record: next });
      await this.store.save(next);
      if (epoch === this.epoch) this.update({ record: next });
    } catch (cause) { const error = cause instanceof RecoveryError ? cause : new RecoveryError("storage"); if (epoch === this.epoch) this.update({ problem: error.reason, recovered: true }); throw error; }
    finally { if (epoch === this.epoch) { this.localPicker = false; this.update({ busy: false }); } }
  }
  release(id: string, problem?: RecoveryProblem) { if (this.view.record?.id === id) { this.localPicker = false; this.update({ recovered: true, problem: problem ?? this.view.problem }); } }
  async stage(id: string, owner: ShareOwner, forms: PhoneForms, live = () => true): Promise<string> {
    const record = this.view.record;
    if (!record || record.id !== id || this.view.busy || this.localPicker) throw new RecoveryError("busy");
    readCheckpoint(record, this.now());
    if (!sameOwner(record.owner, owner)) throw new RecoveryError("owner");
    const key = `send:${record.sessionId}`;
    if (forms.locked(key)) throw new RecoveryError("locked");
    const revision = forms.snapshot(), epoch = this.epoch;
    const previous = forms.draft<ComposerDraft>(key, { prompt: "", photos: [] });
    // A request that completed outside this screen might have consumed the
    // original checkpoint text. Never re-introduce it as a fresh prompt.
    if (forms.state(key)?.command?.status === "completed") throw new RecoveryError("changed");
    const next = merged(previous, record.draft);
    let release: (() => void) | undefined;
    this.update({ busy: true });
    try {
      // Native journals save the destination before erasing the picker file.
      // A crash between those writes only leaves a mergeable duplicate photo.
      release = await forms.persistDraft(key, next);
      await this.store.clear();
      if (epoch !== this.epoch) throw new RecoveryError("changed");
      if (!live() || forms.locked(key) || forms.snapshot() !== revision) {
        await this.store.save(record); throw new RecoveryError(forms.locked(key) ? "locked" : "changed");
      }
      forms.edit(key, next); this.update({ record: undefined, recovered: false, problem: undefined }); return record.sessionId;
    } catch (cause) { if (epoch === this.epoch) this.update({ recovered: true }); throw cause instanceof RecoveryError ? cause : new RecoveryError("storage"); }
    finally { release?.(); if (epoch === this.epoch) this.update({ busy: false }); }
  }
  discard(): Promise<void> { return this.clearing ??= this.clear().finally(() => { this.clearing = undefined; }); }
  private async clear(): Promise<void> {
    // Forgetting cancels late SDK callbacks, without waiting for a selector.
    ++this.epoch; this.localPicker = false; this.update({ busy: true });
    try { await this.store.clear(); this.update({ loaded: true, record: undefined, recovered: false, problem: undefined }); }
    catch { this.update({ recovered: true, problem: "storage" }); throw new RecoveryError("storage"); }
    finally { this.update({ busy: false }); }
  }
}
