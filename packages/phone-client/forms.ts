import type { PhoneCommand, PhoneCommandCheckpoint } from "./operations";

export interface PhoneFormState {
  command?: PhoneCommand<unknown>;
  pending: boolean;
  result?: unknown;
  error?: string;
}
type Entry = PhoneFormState & { attempt?: Promise<unknown> };
export interface PhoneFormPersistence {
  accepts(key: string): boolean;
  blocked(): boolean;
  changed(): void;
  flush(): Promise<void>;
  stageDraft(key: string, draft: unknown): Promise<() => void>;
  beforeDispatch(key: string, record: PhoneCommandCheckpoint): Promise<void>;
  afterAttempt(): Promise<void>;
}

/** Drafts/intents survive navigation, with optional durable platform hooks. No automatic replay. */
export class PhoneForms {
  constructor(private readonly persistence?: PhoneFormPersistence) {}
  private revision = 0;
  private readonly listeners = new Set<() => void>();
  private readonly entries = new Map<string, Entry>();
  private readonly drafts = new Map<string, unknown>();
  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  readonly snapshot = () => this.revision;
  private changed() { this.revision++; this.persistence?.changed(); for (const listener of this.listeners) listener(); }

  rows(): Array<{ key: string; draft?: unknown; state?: PhoneFormState }> {
    return [...new Set([...this.drafts.keys(), ...this.entries.keys()])].map((key) => ({ key, draft: this.drafts.get(key), state: this.entries.get(key) }));
  }
  restore(key: string, draft: unknown, command?: PhoneCommand<unknown>): void {
    if (this.drafts.has(key) || this.entries.has(key)) throw new Error("A saved form cannot replace a live form.");
    this.drafts.set(key, draft);
    if (command) this.entries.set(key, { command, pending: false });
    this.changed();
  }
  flush(): Promise<void> { return this.persistence?.flush() ?? Promise.resolve(); }
  persistDraft(key: string, draft: unknown): Promise<() => void> {
    if (this.locked(key)) return Promise.reject(new Error("Resolve this submitted request before replacing its draft."));
    return this.persistence?.accepts(key) ? this.persistence.stageDraft(key, draft) : Promise.resolve(() => {});
  }

  state(key: string): PhoneFormState | undefined { return this.entries.get(key); }
  unresolved(): Array<{ key: string; state: PhoneFormState }> { return [...this.entries].filter(([key]) => this.locked(key)).map(([key, state]) => ({ key, state })); }
  draft<T>(key: string, fallback: T): T { return (this.drafts.get(key) as T | undefined) ?? fallback; }
  locked(key: string): boolean {
    if (this.persistence?.accepts(key) && this.persistence.blocked()) return true;
    const entry = this.entries.get(key);
    return !!entry && (entry.pending || ["sending", "retryable", "unknown"].includes(entry.command?.status ?? ""));
  }
  edit<T>(key: string, value: T): void {
    if (this.locked(key)) throw new Error("Resolve this submitted request before editing it.");
    this.entries.delete(key); this.drafts.set(key, value); this.changed();
  }

  submit<T>(key: string, prepare: () => PhoneCommand<T>): Promise<T> {
    if (this.persistence?.accepts(key) && this.persistence.blocked()) return Promise.reject(new Error("Wait for saved requests to be checked."));
    let entry = this.entries.get(key);
    if (!entry?.command) {
      try { entry = { command: prepare() as PhoneCommand<unknown>, pending: false }; }
      catch (cause) {
        this.entries.set(key, { pending: false, error: cause instanceof Error ? cause.message : "The request could not be prepared." });
        this.changed(); return Promise.reject(cause);
      }
      this.entries.set(key, entry);
    }
    return this.run<T>(key, entry);
  }

  retry(key: string): Promise<unknown> {
    const entry = this.entries.get(key);
    if (!entry?.command) return Promise.reject(new Error("There is no submitted request to retry."));
    return this.run(key, entry);
  }

  private run<T>(key: string, entry: Entry): Promise<T> {
    if (entry.pending && entry.attempt) return entry.attempt as Promise<T>;
    entry.pending = true; entry.error = undefined;
    const durable = this.persistence?.accepts(key) ? this.persistence : undefined;
    const promise = entry.command!.run(durable ? (record) => durable.beforeDispatch(key, record) : undefined).then((result) => {
      entry.result = result; return result as T;
    }, (cause) => {
      entry.error = cause instanceof Error ? cause.message : "The desktop did not confirm the request.";
      throw cause;
    }).finally(async () => { if (durable) await durable.afterAttempt().catch(() => undefined); entry.pending = false; this.changed(); });
    entry.attempt = promise; this.entries.set(key, entry); this.changed(); return promise;
  }

  /** A new decision after uncertainty requires an explicit history/state check. */
  reset(key: string, checked = false): void {
    const entry = this.entries.get(key);
    if (entry?.pending || entry?.command?.status === "sending") throw new Error("The request is still being submitted.");
    if (entry && ["retryable", "unknown"].includes(entry.command?.status ?? "") && !checked) throw new Error("Check history and state before making a new decision.");
    this.entries.delete(key); this.drafts.delete(key); this.changed();
  }
}
