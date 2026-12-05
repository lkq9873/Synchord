import { withSeenFailures } from "../../../desktop/src/backgroundWork";
import { keptShelfRecord, readShelfRecord, withoutShelfKeys, withShelfKeys, type ShelfRecord } from "../../../desktop/src/taskShelf";

/**
 * What this phone cleared from its Tasks page and which failures it showed,
 * by conversation (the desktop's `taskShelf`): kept in the app's
 * own encrypted file, never sent to the computer, which keeps its own. Which
 * groups are folded is for this run of the app only.
 */
export interface TaskShelfRecord { version: 1; cleared: ShelfRecord; seen: ShelfRecord }
export interface TaskShelfIO { load(): Promise<unknown>; save(record: TaskShelfRecord): Promise<void> }
export interface TaskShelfView {
  /** The record is read; until then nothing is cleared or looked at. */
  loaded: boolean;
  cleared: ShelfRecord;
  seen: ShelfRecord;
  /** Conversations whose group is folded. */
  folded: ReadonlySet<string>;
  /** Conversations whose Completed is open. */
  completedOpen: ReadonlySet<string>;
}

export function readTaskShelf(value: unknown): TaskShelfRecord {
  const record = value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {};
  return { version: 1, cleared: keptShelfRecord(readShelfRecord(record.cleared)), seen: keptShelfRecord(readShelfRecord(record.seen)) };
}

const toggled = (set: ReadonlySet<string>, id: string) => { const next = new Set(set); if (!next.delete(id)) next.add(id); return next; };

export class TaskShelf {
  private view: TaskShelfView;
  private readonly listeners = new Set<() => void>();
  private started?: Promise<void>;
  /** Without storage (tests, pictures) it holds the page's state in memory. */
  constructor(private readonly io?: TaskShelfIO) {
    this.view = { loaded: !io, cleared: {}, seen: {}, folded: new Set(), completedOpen: new Set() };
  }
  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  readonly snapshot = () => this.view;

  initialize(): Promise<void> {
    return this.started ??= (async () => {
      let record = readTaskShelf(undefined);
      // An unreadable record starts empty; the next change writes it anew.
      try { record = readTaskShelf(await this.io?.load()); } catch { /* empty */ }
      this.set({ loaded: true, cleared: record.cleared, seen: record.seen });
    })();
  }

  /** Takes the finished off the list, by conversation; their Completed folds again. */
  clear(keys: Record<string, readonly string[]>): void {
    let cleared = this.view.cleared;
    for (const [sessionId, list] of Object.entries(keys)) cleared = withShelfKeys(cleared, sessionId, list);
    if (cleared === this.view.cleared) return;
    this.change({ cleared, completedOpen: new Set([...this.view.completedOpen].filter((id) => !(id in keys))) });
  }

  /** Cleared ones at hand again: they are listed once they finish. */
  restore(sessionId: string, keys: readonly string[]): void {
    this.change({ cleared: withoutShelfKeys(this.view.cleared, sessionId, keys) });
  }

  /** The conversation's failures, as the page showed them. */
  see(sessionId: string, failures: string[]): void {
    const seen = withSeenFailures(this.view.seen, sessionId, failures);
    this.change({ seen: seen === this.view.seen ? seen : keptShelfRecord(seen) });
  }

  toggleGroup(sessionId: string): void { this.set({ folded: toggled(this.view.folded, sessionId) }); }
  toggleCompleted(sessionId: string): void { this.set({ completedOpen: toggled(this.view.completedOpen, sessionId) }); }

  private change(next: Partial<TaskShelfView>): void {
    if (!this.view.loaded || (Object.keys(next) as Array<keyof TaskShelfView>).every((key) => next[key] === this.view[key])) return;
    this.set(next);
    const { cleared, seen } = this.view;
    if (this.io) void this.io.save({ version: 1, cleared, seen }).catch(() => undefined);
  }

  private set(next: Partial<TaskShelfView>): void {
    this.view = { ...this.view, ...next };
    for (const listener of this.listeners) listener();
  }
}
