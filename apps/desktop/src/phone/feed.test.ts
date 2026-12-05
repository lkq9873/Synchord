import { describe, expect, it } from "vitest";

import type { SessionEvent } from "../generated/SessionEvent";
import { SessionFeed, type FeedState, type FeedTransport } from "./feed";

const message = (seq: number, turnId: string, text: string): SessionEvent => ({ sessionId: "s1", seq, turnId, event: { type: "agent_message_chunk", text } } as SessionEvent);
const started = (seq: number, turnId: string): SessionEvent => ({ sessionId: "s1", seq, turnId, event: { type: "turn_started", prompt: "Hi", attachments: [] } } as SessionEvent);

/** A transport with a recorded history, two events a page; the head is the test's. */
function transport(history: SessionEvent[], head: { value: number }) {
  const calls: string[] = [];
  let generation = 1;
  const fake: FeedTransport & { reconnect(): void } = {
    get generation() { return generation; },
    open: true,
    async watch(sessionIds) { calls.push(`watch:${sessionIds.join(",")}`); return { heads: { s1: head.value } }; },
    async unwatch() { calls.push("unwatch"); },
    async rpc<T>(method: string, params: Record<string, unknown>) {
      calls.push(`${method}:${String(params.afterSeq ?? "")}`);
      if (method === "session.inspect") return { session: { sessionId: "s1" }, snapshot: { workspacePath: "/w" }, live: true } as T;
      const after = Number(params.afterSeq);
      const page = history.filter((event) => event.seq > after).slice(0, 2);
      return { events: page, hasMore: history.some((event) => event.seq > (page.at(-1)?.seq ?? after)) } as T;
    },
    reconnect() { generation += 1; },
  };
  return { fake, calls };
}

describe("a conversation opened on the phone", () => {
  it("keeps history but clears capabilities immediately on disconnect/service replacement and ignores an old reinspect", async () => {
    const { fake } = transport([started(1, "t1")], { value: 1 });
    let state: FeedState = { events: [], loading: true };
    const feed = new SessionFeed(fake, "s1", (value) => { state = value; }); await feed.sync();
    expect(state.view).toBeDefined();
    let complete!: (value: unknown) => void; const rpc = fake.rpc;
    fake.rpc = async <T,>(): Promise<T> => await new Promise<unknown>((done) => { complete = done; }) as T;
    const old = feed.reinspect(); feed.disconnected(); fake.reconnect();
    expect(state.view).toBeUndefined(); expect(state.events).toHaveLength(1);
    fake.rpc = rpc; const fresh = feed.sync(); expect(state.view).toBeUndefined(); await fresh;
    const current = state.view; complete({ session: { sessionId: "wrong" }, snapshot: { acceptsImagePrompts: true } }); await old;
    expect(state.view).toBe(current); feed.stop();
  });
  it("watches first, reads history to the head, and applies live events once", async () => {
    const history = [started(1, "t1"), message(2, "t1", "Hel"), message(3, "t1", "lo")];
    const { fake, calls } = transport(history, { value: 3 });
    let state: FeedState = { events: [], loading: true };
    const feed = new SessionFeed(fake, "s1", (next) => { state = next; });
    const syncing = feed.sync();
    // An event that arrives while history is read is held, then merged once.
    feed.receive(message(3, "t1", "lo"));
    feed.receive(message(4, "t1", "!"));
    await syncing;
    expect(calls).toEqual(["watch:s1", "session.inspect:", "session.events:0", "session.events:2"]);
    expect(state.events.map((event) => event.seq)).toEqual([1, 2, 3, 4]);
    expect(state.loading).toBe(false);
    // Live now; a repeat is passed over, another conversation's ignored.
    feed.receive(message(4, "t1", "!"));
    feed.receive({ ...message(5, "t1", "x"), sessionId: "other" });
    feed.receive(message(5, "t1", " Bye."));
    expect(state.events.map((event) => event.seq)).toEqual([1, 2, 3, 4, 5]);
  });

  it("reads only what it missed on a new connection", async () => {
    const history = [started(1, "t1"), message(2, "t1", "a"), message(3, "t1", "b")];
    const head = { value: 3 };
    const { fake, calls } = transport(history, head);
    let state: FeedState = { events: [], loading: true };
    const feed = new SessionFeed(fake, "s1", (next) => { state = next; });
    await feed.sync();
    feed.disconnected();
    history.push(message(4, "t1", "c"));
    head.value = 4;
    fake.reconnect();
    calls.length = 0;
    await feed.sync();
    expect(calls).toEqual(["watch:s1", "session.inspect:", "session.events:3"]);
    expect(state.events.map((event) => event.seq)).toEqual([1, 2, 3, 4]);
    // Synced once per connection.
    await feed.sync();
    expect(calls.length).toBe(3);
    feed.stop();
  });

  it("says why history could not be read, and can try again", async () => {
    const { fake } = transport([], { value: 2 });
    fake.rpc = async () => { throw new Error("service unavailable"); };
    let state: FeedState = { events: [], loading: true };
    const feed = new SessionFeed(fake, "s1", (next) => { state = next; });
    await feed.sync();
    expect(state.error).toBe("service unavailable");
    fake.rpc = (async <T,>(method: string) => (method === "session.inspect" ? { session: {}, snapshot: {}, live: true } : { events: [started(1, "t"), message(2, "t", "ok")], hasMore: false }) as T) as FeedTransport["rpc"];
    await feed.sync();
    expect(state.error).toBeUndefined();
    expect(state.events).toHaveLength(2);
  });
});
