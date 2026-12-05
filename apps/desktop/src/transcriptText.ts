import type { SessionEvent } from "./generated/SessionEvent";

/** Resolve authoritative text revisions for presentation, search and export.
 * The durable event stream stays intact. A snapshot replaces only its own
 * turn/channel, including an empty replacement; other events keep their order.
 */
export function canonicalTextEvents(events: readonly SessionEvent[]): SessionEvent[] {
  const result: (SessionEvent | undefined)[] = [];
  const positions = new Map<string, number[]>();
  for (const event of events) {
    const type = event.event.type;
    const message = type === "agent_message_chunk" || type === "agent_message_snapshot";
    const thought = type === "agent_thought_chunk" || type === "agent_thought_snapshot";
    if (!message && !thought) {
      result.push(event);
      continue;
    }
    const key = JSON.stringify([event.turnId ?? null, message ? "message" : "thought"]);
    const previous = positions.get(key) ?? [];
    if (type === "agent_message_snapshot" || type === "agent_thought_snapshot") {
      const first = previous[0] ?? result.length;
      for (const index of previous) result[index] = undefined;
      result[first] = {
        ...event,
        event: { type: message ? "agent_message_chunk" : "agent_thought_chunk", text: event.event.text },
      };
      positions.set(key, [first]);
    } else {
      previous.push(result.length);
      positions.set(key, previous);
      result.push(event);
    }
  }
  return result.filter((event): event is SessionEvent => event !== undefined);
}
