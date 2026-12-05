import { defaultSessionTransport, launchModelChoices, launchReasoningEfforts } from "./agentTransports";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import type { SessionTransport } from "./generated/SessionTransport";

/**
 * What a new conversation starts on, remembered for each Agent: the model and
 * effort its last new conversation began with.
 *
 * The start page kept one model and effort for whichever Agent it showed. When
 * opening a conversation turned the page to that conversation's Agent, the
 * model, effort and route of the Agent before stayed behind: the page offered
 * Antigravity with Codex's route, and starting it failed ("the selected
 * transport is not supported by this Agent"), until the Agent was picked again. An Agent now always comes with its own route and
 * its own last choice, read against its present catalog.
 */
export const LAUNCH_CHOICES_KEY = "synchord.launch.choices.v1";

export interface LaunchChoice {
  model?: string;
  reasoningEffort?: string;
}

type Choices = Partial<Record<AgentKind, LaunchChoice>>;

function storage(): Pick<Storage, "getItem" | "setItem"> {
  return globalThis.localStorage ?? { getItem: () => null, setItem: () => undefined };
}

export function readLaunchChoices(store: Pick<Storage, "getItem"> = storage()): Choices {
  try {
    const value: unknown = JSON.parse(store.getItem(LAUNCH_CHOICES_KEY) ?? "{}");
    if (!value || typeof value !== "object" || Array.isArray(value)) return {};
    const choices: Choices = {};
    for (const [agent, choice] of Object.entries(value)) {
      if (!choice || typeof choice !== "object" || Array.isArray(choice)) continue;
      const { model, reasoningEffort } = choice as Record<string, unknown>;
      choices[agent as AgentKind] = {
        ...(typeof model === "string" && model ? { model } : {}),
        ...(typeof reasoningEffort === "string" && reasoningEffort ? { reasoningEffort } : {}),
      };
    }
    return choices;
  } catch {
    return {};
  }
}

/** The choice a new conversation began with, as its Agent's next. */
export function rememberLaunchChoice(agent: AgentKind, choice: LaunchChoice, store: Pick<Storage, "getItem" | "setItem"> = storage()): void {
  const next = { ...readLaunchChoices(store), [agent]: {
    ...(choice.model ? { model: choice.model } : {}),
    ...(choice.reasoningEffort ? { reasoningEffort: choice.reasoningEffort } : {}),
  } };
  try {
    store.setItem(LAUNCH_CHOICES_KEY, JSON.stringify(next));
  } catch {
    // Without storage the page starts on the Agent's defaults.
  }
}

export interface LaunchSelection {
  transport: SessionTransport;
  model: string;
  reasoningEffort: string;
}

/**
 * An Agent's route, model and effort for the start page: its primary route;
 * a remembered model it still lists (Muse Code's catalog can be partial, so
 * its own is kept), else its default; a remembered effort that model takes,
 * else the default.
 */
export function launchSelection(agent: AgentDescriptor, remembered: LaunchChoice | undefined): LaunchSelection {
  const transport = defaultSessionTransport(agent);
  const route = agent.transports?.find((candidate) => candidate.id === transport);
  // Muse Code's Contributor is a switch chosen as a conversation starts, not a model: a `-contributor` twin remembered from before
  // starts as its plain model, Contributor left to the switch.
  const asRemembered = remembered?.model ?? "";
  const wanted = agent.id === "muse" ? asRemembered.replace(/-contributor$/, "") : asRemembered;
  const models = launchModelChoices(agent, route, wanted);
  const model = wanted && (agent.id === "muse" || models.length === 0 || models.some((choice) => choice.value === wanted)) ? wanted : "";
  const effort = remembered?.reasoningEffort ?? "";
  const reasoningEffort = effort && launchReasoningEfforts(agent, model, transport).includes(effort) ? effort : "";
  return { transport, model, reasoningEffort };
}
