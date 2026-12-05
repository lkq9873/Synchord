import type { ReadSessionEventsResponse } from "../generated/ReadSessionEventsResponse";
import type { SessionEvent } from "../generated/SessionEvent";
import type { PhoneSessionView } from "../phoneContract";
import { appendSessionEvent, mergeSessionEvents } from "../sessionHydration";

export interface FeedState {
  view?: PhoneSessionView;
  events: SessionEvent[];
  loading: boolean;
  error?: string;
}

/** What a feed needs of the gateway and the socket; tests give their own. */
export interface FeedTransport {
  readonly generation: number;
  readonly open: boolean;
  watch(sessionIds: string[]): Promise<{ heads: Record<string, number> }>;
  unwatch(sessionIds: string[]): Promise<unknown>;
  rpc<T>(method: string, params: Record<string, unknown>): Promise<T>;
}

/**
 * One open conversation on the phone: its recorded history and its live
 * events, each applied once.
 * The watch comes first and live events are held meanwhile; history is read
 * up to the head the watch reported, then the held events are merged by their
 * sequence. A new connection watches again and reads only what was missed.
 */
export class SessionFeed {
  private events: SessionEvent[] = [];
  /** Live events that arrived while history was read; none once caught up. */
  private held: SessionEvent[] | undefined;
  private lastSeq = 0;
  private view?: PhoneSessionView;
  private synced = -1;
  private stopped = false;
  private error?: string;

  constructor(
    private readonly transport: FeedTransport,
    readonly sessionId: string,
    private readonly onChange: (state: FeedState) => void,
  ) {}

  /** Watch and catch up on the current connection, once per connection. */
  async sync(): Promise<void> {
    const generation = this.transport.generation;
    if (this.stopped || !this.transport.open || this.synced === generation) return;
    this.synced = generation;
    this.held = [];
    // History stays visible, but a replacement process must report its own
    // image/settings capabilities before they can enable composer controls.
    this.view = undefined;
    this.error = undefined;
    this.emit();
    try {
      const { heads } = await this.transport.watch([this.sessionId]);
      const head = heads[this.sessionId] ?? 0;
      const view = await this.transport.rpc<PhoneSessionView>("session.inspect", { sessionId: this.sessionId });
      const replayed: SessionEvent[] = [];
      let afterSeq = this.lastSeq;
      while (afterSeq < head) {
        const page = await this.transport.rpc<ReadSessionEventsResponse>("session.events", { sessionId: this.sessionId, afterSeq });
        replayed.push(...page.events);
        const last = page.events.at(-1);
        if (!page.hasMore || !last || last.seq >= head) break;
        if (last.seq <= afterSeq) throw new Error("The history reported more without moving on.");
        afterSeq = last.seq;
      }
      // A connection that changed meanwhile is caught up by its own sync.
      if (this.stopped || !this.transport.open || this.transport.generation !== generation) return;
      const held = this.held ?? [];
      this.view = view;
      this.events = mergeSessionEvents([...this.events, ...replayed], held);
      this.lastSeq = Math.max(this.lastSeq, ...replayed.map((event) => event.seq), ...held.map((event) => event.seq));
      this.held = undefined;
      this.emit();
    } catch (cause) {
      if (this.stopped || this.transport.generation !== generation) return;
      this.synced = -1;
      this.held = undefined;
      this.error = cause instanceof Error ? cause.message : String(cause);
      this.emit();
    }
  }

  /** A live event; one already applied is passed over. */
  receive(event: SessionEvent): void {
    if (this.stopped || event.sessionId !== this.sessionId) return;
    if (this.held) {
      this.held.push(event);
      return;
    }
    if (this.synced !== this.transport.generation || event.seq <= this.lastSeq) return;
    this.lastSeq = event.seq;
    this.events = appendSessionEvent(this.events, event);
    this.emit();
  }

  /** The conversation's state read again: its settings once a change from here was taken. */
  async reinspect(): Promise<void> {
    if (this.stopped || !this.view) return;
    const generation = this.transport.generation, previous = this.view;
    try {
      const view = await this.transport.rpc<PhoneSessionView>("session.inspect", { sessionId: this.sessionId });
      if (this.stopped || !this.transport.open || this.transport.generation !== generation || this.view !== previous) return;
      this.view = view; this.emit();
    } catch { /* the next catch-up reads it */ }
  }

  /** The connection dropped: what follows is read again on the next one. */
  disconnected(): void {
    this.synced = -1;
    this.held = undefined;
    this.view = undefined;
    this.emit();
  }

  stop(): void {
    this.stopped = true;
    if (this.transport.open) void this.transport.unwatch([this.sessionId]).catch(() => undefined);
  }

  private emit(): void {
    this.onChange({
      view: this.view,
      events: this.events,
      loading: this.held !== undefined && this.events.length === 0,
      ...(this.error ? { error: this.error } : {}),
    });
  }
}
