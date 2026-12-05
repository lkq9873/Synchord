import { catalogModelChoices, launchReasoningEfforts } from "../../apps/desktop/src/agentTransports";
import { orderEffortScale } from "../../apps/desktop/src/effortScale";
import type { AgentDescriptor } from "../../apps/desktop/src/generated/AgentDescriptor";
import type { SessionConfigOption } from "../../apps/desktop/src/generated/SessionConfigOption";
import type { SessionEvent } from "../../apps/desktop/src/generated/SessionEvent";
import type { PhoneAgent, PhoneCatalog, PhoneSessionView } from "../../apps/desktop/src/phoneContract";

/** Menus preserve the same vendor order, notices and legacy aliases everywhere. */
export function modelsFor(agent: PhoneAgent | undefined, current = "") {
  return agent?.launch.model ? catalogModelChoices(agent, current) : [];
}

export function effortsFor(agent: PhoneAgent, model: string): string[] {
  return launchReasoningEfforts({ id: agent.id, reasoningEfforts: agent.reasoningEfforts, modelReasoningEfforts: agent.modelReasoningEfforts } as AgentDescriptor, model);
}

/** Latest conversation's available Agent, otherwise the first available one. */
export function firstAgent(agents: PhoneAgent[], catalog: PhoneCatalog): PhoneAgent | undefined {
  const recent = [...catalog.sessions].sort((a, b) => b.updatedAtUnixMs - a.updatedAtUnixMs);
  const latest = recent.map((session) => agents.find((agent) => agent.id === session.agent && agent.available)).find(Boolean);
  return latest ?? agents.find((agent) => agent.available);
}

/** Live config after an inspected snapshot wins; replay before it is ignored. */
export function currentConfigOptions(view: PhoneSessionView | undefined, events: SessionEvent[]): SessionConfigOption[] {
  let options = view?.snapshot.configOptions ?? [];
  const after = view?.snapshot.seq ?? 0;
  for (const event of events) {
    if (event.seq > after && event.event.type === "config_options_changed") options = event.event.config_options;
  }
  return options;
}

export function phoneSettings(options: SessionConfigOption[]): SessionConfigOption[] {
  return options.filter((option) => (option.id === "model" || option.id === "reasoning_effort") && option.choices.length > 0)
    .map((option) => option.id === "reasoning_effort" ? { ...option, choices: orderEffortScale(option.choices) } : option);
}
