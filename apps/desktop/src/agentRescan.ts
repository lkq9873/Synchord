import type { AgentDescriptor } from "./generated/AgentDescriptor";

export function describeAgentRescan(previous: AgentDescriptor[], current: AgentDescriptor[]): string {
  const previousById = new Map(previous.map((agent) => [agent.id, agent]));
  const changes: string[] = [];

  for (const agent of current) {
    const before = previousById.get(agent.id);
    if (!before?.available && agent.available) {
      changes.push(`${agent.name} is now available`);
    } else if (before?.available && !agent.available) {
      changes.push(`${agent.name} is no longer available`);
    } else if (before?.available && agent.available && before.version !== agent.version) {
      changes.push(`${agent.name} changed from ${before.version ?? "an unknown version"} to ${agent.version ?? "an unknown version"}`);
    } else if (before?.available && agent.available && before.path !== agent.path) {
      changes.push(`${agent.name} executable path changed`);
    }
  }

  const available = current.filter((agent) => agent.available).length;
  const availability = `${available} ${available === 1 ? "Agent" : "Agents"} available.`;
  return changes.length > 0
    ? `${changes.join("; ")}. ${availability}`
    : `No installation, path, or version changes detected. ${availability}`;
}
