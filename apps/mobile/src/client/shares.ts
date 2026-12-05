import type { SharePayload } from "expo-sharing";
import { PHONE_IMAGE_LIMITS } from "../../../desktop/src/phoneContract";
import { PhoneImageError, phoneImages } from "../../../../packages/phone-client/images";
import type { PhoneForms } from "../../../../packages/phone-client/forms";
import { pairedOrigin } from "../../../../packages/phone-client/nativePairing";
import type { NativePairing } from "./pairing";
import type { ComposerDraft, PickedPhoto } from "./photos";
import { copyComposerDraft } from "./pickerRecovery";

export type ShareOwner = Pick<NativePairing, "origin" | "serverId" | "deviceId">;
export type ShareProblem = "unsupported" | "text" | "images" | "count" | "total" | "full" | "read" | "intake" | "locked" | "owner" | "storage" | "invalid" | "changed";
export class ShareError extends Error {
  constructor(readonly reason: ShareProblem) { super(reason); this.name = "ShareError"; }
}
export type SharedEntry = { id: number; receipt: string; owner?: ShareOwner; status: "preparing" | "ready" | "error"; draft?: ComposerDraft; error?: ShareProblem; target?: { owner: ShareOwner; sessionId: string } };
export type ShareView = { entries: readonly SharedEntry[]; notice?: ShareProblem; loaded: boolean; busy: boolean; saving: boolean; problem?: ShareProblem };
export const SHARE_STORE_LIMIT = 40 * 1024 * 1024;
export type ShareRecord = { version: 1 | 2; serial: number; entries: SharedEntry[]; intakes?: string[] };
export interface ShareStore { load(): Promise<unknown>; save(record: ShareRecord): Promise<void>; clear(): Promise<void> }
export interface ShareDestination {
  owner: ShareOwner; forms: PhoneForms;
  hasShare(receipt: string, sessionId: string): boolean;
  acceptShare(receipt: string, sessionId: string, draft: () => ComposerDraft): Promise<void>;
}
type SharePlan = { prompt: string; pictures: Array<{ uri: string; mimeType: string }> };
type ImportPhoto = (uri: string, mimeType: string, index: number) => Promise<PickedPhoto>;

export function shareOwner(device: ShareOwner): ShareOwner { return { origin: device.origin, serverId: device.serverId, deviceId: device.deviceId }; }
const sameOwner = (a: ShareOwner, b: ShareOwner) => a.origin === b.origin && a.serverId === b.serverId && a.deviceId === b.deviceId;
const validId = (s: unknown): s is string => typeof s === "string" && !!s && s.length <= 128 && !/[\u0000-\u001f\u007f]/.test(s);
function readOwner(owner: ShareOwner): ShareOwner {
  const ownerId = (s: unknown) => typeof s === "string" && !!s && s.length <= 512 && !/[\u0000-\u001f\u007f]/.test(s);
  if (!owner || !ownerId(owner.serverId) || !ownerId(owner.deviceId) || typeof owner.origin !== "string") throw new ShareError("invalid");
  if (!pairedOrigin(owner.origin)) throw new ShareError("invalid");
  return shareOwner(owner);
}
/** Only prepared portable bytes and display metadata enter encrypted storage.
 * An interrupted decoder becomes a visible re-share request, never a URI job. */
export function readShareRecord(raw: unknown): ShareRecord {
  const r = raw as Partial<ShareRecord> | null;
  if (!r || ![1, 2].includes(r.version ?? 0) || !Number.isSafeInteger(r.serial) || r.serial! < 0 || !Array.isArray(r.entries) || r.entries.length > 3) throw new ShareError("invalid");
  if (r.version === 1 && r.intakes !== undefined || r.version === 2 && (!Array.isArray(r.intakes) || r.intakes.length > 32)) throw new ShareError("invalid");
  const intakes = (r.intakes ?? []).map((id) => { if (!validId(id)) throw new ShareError("invalid"); return id; });
  if (new Set(intakes).size !== intakes.length) throw new ShareError("invalid");
  const ids = new Set<number>(), receipts = new Set<string>();
  const entries = r.entries.map((entry) => {
    if (!entry || !Number.isSafeInteger(entry.id) || entry.id < 1 || entry.id > r.serial! || ids.has(entry.id) || !validId(entry.receipt) || receipts.has(entry.receipt)
      || !["ready", "error"].includes(entry.status)) throw new ShareError("invalid");
    ids.add(entry.id); receipts.add(entry.receipt);
    const owner = entry.owner ? readOwner(entry.owner) : undefined;
    let draft: ComposerDraft | undefined;
    try { draft = entry.status === "ready" ? copyComposerDraft(entry.draft) : undefined; } catch { throw new ShareError("invalid"); }
    if (draft && !draft.prompt.trim() && !draft.photos.length) throw new ShareError("invalid");
    const error = entry.status === "error" ? entry.error : undefined;
    if (entry.status === "error" && !["unsupported", "text", "images", "count", "total", "read"].includes(error ?? "")) throw new ShareError("invalid");
    let target: SharedEntry["target"];
    if (entry.target) {
      if (!draft || typeof entry.target.sessionId !== "string" || !entry.target.sessionId || entry.target.sessionId.length > 512 || /[\u0000-\u001f\u007f]/.test(entry.target.sessionId)) throw new ShareError("invalid");
      target = { owner: readOwner(entry.target.owner), sessionId: entry.target.sessionId };
      if (owner && !sameOwner(owner, target.owner)) throw new ShareError("invalid");
    }
    return { id: entry.id, receipt: entry.receipt, status: entry.status, ...(owner ? { owner } : {}), ...(draft ? { draft } : {}), ...(error ? { error } : {}), ...(target ? { target } : {}) };
  });
  const record: ShareRecord = { version: 2, serial: r.serial!, entries, intakes };
  if (new TextEncoder().encode(JSON.stringify(record)).length + 28 > SHARE_STORE_LIMIT) throw new ShareError("invalid");
  return record;
}

/** The gateway's prompt bound, in UTF-8 bytes, without a browser or Buffer. */
function checkText(value: string): string {
  if (/[\p{Cs}\x00]/u.test(value)) throw new ShareError("text");
  let size = 0;
  for (const char of value) { const code = char.codePointAt(0)!; size += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4; if (size > 32768) throw new ShareError("text"); }
  return value;
}
function planShare(payloads: readonly SharePayload[]): SharePlan {
  // Bound before walking an arbitrary share list. The image count is checked
  // separately, so text plus eight pictures can still fit.
  if (!Array.isArray(payloads) || !payloads.length || payloads.length > PHONE_IMAGE_LIMITS.count + 1) throw new ShareError("count");
  const text: string[] = [], pictures: SharePlan["pictures"] = [];
  for (const payload of payloads) {
    if (!payload || typeof payload.value !== "string" || !payload.value) throw new ShareError("unsupported");
    const type = payload.shareType ?? "text", mime = payload.mimeType ?? "text/plain";
    if ((type === "text" || type === "url") && mime === "text/plain") text.push(checkText(payload.value));
    else if (type === "image" && typeof mime === "string" && /^image\/[a-z0-9.+-]+$/i.test(mime)) {
      let uri: URL;
      try { uri = new URL(payload.value); } catch { throw new ShareError("unsupported"); }
      if (payload.value.length > 4096 || uri.protocol !== "content:" || !uri.hostname || uri.username || uri.password || uri.hash) throw new ShareError("unsupported");
      pictures.push({ uri: payload.value, mimeType: mime.toLowerCase() });
    } else throw new ShareError("unsupported");
  }
  if (pictures.length > PHONE_IMAGE_LIMITS.count) throw new ShareError("count");
  const prompt = checkText(text.join("\n\n"));
  if (!prompt.trim() && !pictures.length) throw new ShareError("text");
  return { prompt, pictures };
}
const defaultImporter: ImportPhoto = async (...args) => (await import("./photos")).importSharedPhoto(...args);

/** A bounded inbox above the connection. Intake never performs an RPC.
 * The native app persists prepared contents; fixtures can use memory alone. */
export class ShareInbox {
  private view: ShareView;
  private serial = 0;
  private intakes: string[] = [];
  private readonly listeners = new Set<() => void>();
  private jobs: Array<{ id: number; plan: SharePlan }> = [];
  private working = false;
  private loading?: Promise<void>;
  private writes: Promise<unknown> = Promise.resolve();
  private epoch = 0;
  private saving = 0;
  private localTransfers = new Set<number>();
  private cancelled = new Set<number>();
  constructor(private readonly importPhoto: ImportPhoto = defaultImporter, private readonly persistence?: { store: ShareStore; uuid(): string }) {
    this.view = { entries: [], loaded: !persistence, busy: false, saving: false };
  }
  readonly snapshot = () => this.view;
  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private update(next: Partial<ShareView>) { this.view = { ...this.view, ...next }; for (const listener of this.listeners) listener(); }
  private changed(entries: readonly SharedEntry[] = this.view.entries, notice = this.view.notice) { this.update({ entries, notice }); }
  clearNotice(): void { this.view = { ...this.view, notice: undefined }; for (const listener of this.listeners) listener(); }
  report(problem: ShareProblem): void { this.changed(undefined, problem); }
  pauseIntake(): void { this.update({ problem: "intake" }); }
  available(): boolean { return this.view.loaded && !this.view.busy && !this.view.problem; }
  initialize(): Promise<void> {
    if (this.view.loaded) return Promise.resolve();
    return this.loading ??= this.load().finally(() => { this.loading = undefined; });
  }
  private async load(): Promise<void> {
    const epoch = this.epoch;
    try {
      const raw = await this.persistence!.store.load();
      if (epoch !== this.epoch) return;
      const record = raw == null ? { serial: 0, entries: [] } : readShareRecord(raw);
      this.serial = record.serial; this.intakes = "intakes" in record ? record.intakes ?? [] : []; this.update({ loaded: true, entries: record.entries, problem: undefined });
    } catch (cause) { if (epoch === this.epoch) this.update({ problem: cause instanceof ShareError ? cause.reason : "storage" }); }
  }
  private record(entries = this.view.entries): ShareRecord {
    return readShareRecord({ version: 2, serial: this.serial, intakes: this.intakes, entries: entries.map((entry) => entry.status === "preparing" ? { id: entry.id, receipt: entry.receipt, owner: entry.owner, status: "error", error: "read" } : entry) });
  }
  private queue<T>(work: () => Promise<T>): Promise<T> { const next = this.writes.then(work); this.writes = next.catch(() => undefined); return next; }
  async flush(): Promise<void> {
    if (!this.persistence) { this.update({ problem: undefined }); return; }
    if (!this.view.loaded) throw new ShareError("storage");
    const epoch = this.epoch; ++this.saving; this.update({ saving: true });
    try {
      await this.queue(async () => { if (epoch === this.epoch) await this.persistence!.store.save(this.record()); });
      if (epoch === this.epoch) this.update({ problem: undefined });
    } catch { if (epoch === this.epoch) this.update({ problem: "storage" }); throw new ShareError("storage"); }
    finally { --this.saving; this.update({ saving: this.saving > 0 }); }
  }
  retry(): Promise<void> { return this.view.loaded ? this.flush() : this.initialize(); }
  private saveSoon() { if (this.persistence) void this.flush().catch(() => undefined); }

  /** Persist a captured Intent's contents and receipt before acknowledging it.
   * Receipts survive source discard/transfer, so a failed native acknowledgement
   * cannot append the same Intent again, even after a JS restart. */
  async intake(intake: string, payloads: readonly SharePayload[], owner: ShareOwner | undefined, acknowledge: (id: string) => Promise<void>): Promise<void> {
    if (!validId(intake)) throw new ShareError("invalid");
    if (!this.available()) throw new ShareError(this.view.problem ?? "locked");
    const epoch = this.epoch;
    if (!this.intakes.includes(intake) && !this.receive(payloads, owner, intake)) throw new ShareError(this.view.notice ?? "read");
    await this.flush();
    if (epoch !== this.epoch) throw new ShareError("changed");
    await acknowledge(intake);
  }
  receive(payloads: readonly SharePayload[], owner?: ShareOwner, intake?: string): boolean {
    if (!payloads.length) return false;
    if (!this.available()) { this.report(this.view.problem ?? "locked"); return false; }
    if (this.view.entries.length >= 3) { this.changed(undefined, "full"); return false; }
    const id = ++this.serial, receipt = this.persistence?.uuid() ?? `memory-${id}`, binding = owner && shareOwner(owner);
    if (intake) this.intakes = [...this.intakes, intake].slice(-32);
    try {
      const plan = planShare(payloads);
      this.changed([...this.view.entries, { id, receipt, owner: binding, status: plan.pictures.length ? "preparing" : "ready", draft: plan.pictures.length ? undefined : { prompt: plan.prompt, photos: [] } }]);
      if (plan.pictures.length) { this.jobs.push({ id, plan }); void this.process(); }
    } catch (cause) {
      this.changed([...this.view.entries, { id, receipt, owner: binding, status: "error", error: cause instanceof ShareError ? cause.reason : "read" }]);
    }
    this.saveSoon();
    return true;
  }
  /** Pairing removal/replacement also cancels local contents and late decodes. */
  discardAll(clearIntakes = false): void | Promise<void> {
    ++this.epoch; this.jobs = []; this.localTransfers.clear(); this.cancelled.clear();
    if (!this.persistence) { if (clearIntakes) this.intakes = []; this.update({ entries: [], notice: undefined }); return; }
    this.update({ busy: true });
    return this.queue(async () => {
      try {
        // Explicit content discard also retains processed Intent receipts until
        // native acknowledgement succeeds. Pairing removal clears both layers.
        if (!clearIntakes && this.intakes.length) await this.persistence!.store.save(this.record([]));
        else { await this.persistence!.store.clear(); this.intakes = []; }
        this.update({ loaded: true, entries: [], notice: undefined, problem: undefined });
      }
      catch { this.update({ problem: "storage" }); throw new ShareError("storage"); }
      finally { this.update({ busy: false }); }
    });
  }
  discard(id: number): void | Promise<void> {
    if (this.view.busy) throw new ShareError("locked");
    this.jobs = this.jobs.filter((job) => job.id !== id); this.cancelled.add(id);
    if (!this.persistence) { this.changed(this.view.entries.filter((entry) => entry.id !== id)); this.cancelled.delete(id); return; }
    this.update({ busy: true });
    return this.remove(id).finally(() => this.update({ busy: false }));
  }
  private async remove(id: number): Promise<void> {
    const epoch = this.epoch;
    try {
      await this.queue(async () => {
        if (epoch !== this.epoch) throw new ShareError("changed");
        await this.persistence!.store.save(this.record(this.view.entries.filter((entry) => entry.id !== id)));
        if (epoch !== this.epoch) throw new ShareError("changed");
        this.localTransfers.delete(id); this.cancelled.delete(id); this.changed(this.view.entries.filter((entry) => entry.id !== id));
      });
    } catch (cause) {
      if (epoch === this.epoch) this.update({ problem: "storage", entries: this.view.entries.map((entry) => entry.id === id && entry.status === "preparing" ? { ...entry, status: "error", error: "read" } : entry) });
      throw cause instanceof ShareError ? cause : new ShareError("storage");
    }
  }
  private async process(): Promise<void> {
    if (this.working) return;
    this.working = true;
    try {
      while (this.jobs.length) {
        const { id, plan } = this.jobs.shift()!, photos: PickedPhoto[] = [], epoch = this.epoch;
        const live = () => epoch === this.epoch && !this.cancelled.has(id) && this.view.entries.some((entry) => entry.id === id);
        try {
          for (const [index, picture] of plan.pictures.entries()) {
            if (!live()) break;
            photos.push(await this.importPhoto(picture.uri, picture.mimeType, index));
            phoneImages(photos.map((photo) => photo.attachment));
          }
          if (live()) { this.changed(this.view.entries.map((entry) => entry.id === id ? { ...entry, status: "ready", draft: copyComposerDraft({ prompt: plan.prompt, photos }) } : entry)); this.saveSoon(); }
        } catch (cause) {
          if (live()) { this.changed(this.view.entries.map((entry) => entry.id === id ? { ...entry, status: "error", error: cause instanceof PhoneImageError ? cause.reason === "total" ? "total" : "images" : "read" } : entry)); this.saveSoon(); }
        }
      }
    } finally { this.working = false; }
  }
  /** Explicitly append to one unlocked composer, then consume this receipt.
   * The normal composer still owns capability checks, send and retry identity. */
  stage(id: number, owner: ShareOwner, sessionId: string, forms: PhoneForms, destination?: ShareDestination, checked = false): void | Promise<void> {
    if (this.persistence) return this.stageSaved(id, owner, sessionId, forms, destination, checked);
    const entry = this.view.entries.find((entry) => entry.id === id);
    if (!entry || entry.status !== "ready" || !entry.draft) throw new ShareError("read");
    if (entry.owner && !sameOwner(entry.owner, owner)) throw new ShareError("owner");
    const key = `send:${sessionId}`;
    if (forms.locked(key)) throw new ShareError("locked");
    const previous = forms.state(key);
    // A sent draft may still be retained when its screen is not mounted.
    // Do not append already acknowledged text/photos to the next message.
    const acknowledged = previous?.command?.status === "completed" && previous.result !== undefined
      && (typeof previous.result !== "object" || previous.result === null || (previous.result as { accepted?: boolean }).accepted !== false);
    const draft = acknowledged ? { prompt: "", photos: [] } : forms.draft<ComposerDraft>(key, { prompt: "", photos: [] });
    const prompt = checkText(draft.prompt && entry.draft.prompt ? `${draft.prompt}\n\n${entry.draft.prompt}` : draft.prompt || entry.draft.prompt);
    const photos = [...draft.photos, ...entry.draft.photos];
    try { const attachments = phoneImages(photos.map((photo) => photo.attachment)); forms.edit(key, { prompt, photos: photos.map((photo, index) => ({ ...photo, attachment: attachments[index] })) }); }
    catch (cause) { if (cause instanceof PhoneImageError) throw new ShareError(cause.reason === "count" ? "count" : cause.reason === "total" ? "total" : "images"); throw cause; }
    this.discard(id);
  }
  private combined(entry: SharedEntry, forms: PhoneForms, key: string): ComposerDraft {
    const previous = forms.state(key);
    const acknowledged = previous?.command?.status === "completed" && previous.result !== undefined
      && (typeof previous.result !== "object" || previous.result === null || (previous.result as { accepted?: boolean }).accepted !== false);
    const draft = acknowledged ? { prompt: "", photos: [] } : forms.draft<ComposerDraft>(key, { prompt: "", photos: [] });
    const prompt = checkText(draft.prompt && entry.draft!.prompt ? `${draft.prompt}\n\n${entry.draft!.prompt}` : draft.prompt || entry.draft!.prompt);
    try { return copyComposerDraft({ prompt, photos: [...draft.photos, ...entry.draft!.photos] }); }
    catch (cause) {
      try { phoneImages([...draft.photos, ...entry.draft!.photos].map((photo) => photo.attachment)); }
      catch (error) { if (error instanceof PhoneImageError) throw new ShareError(error.reason === "count" ? "count" : error.reason === "total" ? "total" : "images"); }
      throw cause;
    }
  }
  private async stageSaved(id: number, owner: ShareOwner, sessionId: string, forms: PhoneForms, destination: ShareDestination | undefined, checked: boolean) {
    let entry = this.view.entries.find((entry) => entry.id === id);
    if (!entry || entry.status !== "ready" || !entry.draft) throw new ShareError("read");
    if (!this.view.loaded || this.view.busy) throw new ShareError("locked");
    if (!destination || destination.forms !== forms || !sameOwner(destination.owner, owner)) throw new ShareError("owner");
    if ((entry.owner && !sameOwner(entry.owner, owner)) || (entry.target && !sameOwner(entry.target.owner, owner))) throw new ShareError("owner");
    if (entry.target && entry.target.sessionId !== sessionId) throw new ShareError("changed");
    const accepted = destination.hasShare(entry.receipt, sessionId);
    if (entry.target && !accepted && !this.localTransfers.has(id) && !checked) throw new ShareError("changed");
    if (!accepted) this.combined(entry, forms, `send:${sessionId}`);
    if (!accepted && forms.locked(`send:${sessionId}`)) throw new ShareError("locked");
    const epoch = this.epoch; this.update({ busy: true });
    try {
      if (!entry.target) {
        entry = { ...entry, target: { owner: shareOwner(owner), sessionId } };
        this.changed(this.view.entries.map((row) => row.id === id ? entry! : row));
      }
      await this.flush();
      if (epoch !== this.epoch) throw new ShareError("changed");
      this.localTransfers.add(id);
      // Destination draft and its receipt commit together. Even if source
      // cleanup fails, a later send or restart cannot append the share twice.
      // Source encryption can await other callbacks. Merge against the current
      // destination at its commit boundary, never the pre-save draft snapshot.
      await destination.acceptShare(entry.receipt, sessionId, () => this.combined(entry!, forms, `send:${sessionId}`));
      if (epoch !== this.epoch) throw new ShareError("changed");
      await this.remove(id);
    } catch (cause) { throw cause instanceof ShareError ? cause : new ShareError("storage"); }
    finally { if (epoch === this.epoch) this.update({ busy: false }); }
  }
}
