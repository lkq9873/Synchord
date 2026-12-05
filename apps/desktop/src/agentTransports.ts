import { orderEffortScale } from "./effortScale";
import type { SessionConfigChoice } from "./generated/SessionConfigChoice";
import type { SessionAgentSettings } from "./generated/SessionAgentSettings";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentTransportDescriptor } from "./generated/AgentTransportDescriptor";
import type { SessionTransport } from "./generated/SessionTransport";
import type { AgentKind } from "./generated/AgentKind";
import type { AgentModel } from "./generated/AgentModel";

/**
 * The route a new conversation takes. One that is not installed yet is still
 * the Agent's route -- Antigravity's desktop server before its component is
 * fetched -- so the start page can say what is missing rather than fall back
 * to a name the Agent no longer serves.
 */
export function defaultSessionTransport(agent: AgentDescriptor | undefined): SessionTransport {
  return agent?.transports?.find((transport) => transport.preferred && transport.available)?.id
    ?? agent?.transports?.find((transport) => transport.available)?.id
    ?? agent?.transports?.find((transport) => transport.preferred)?.id
    ?? agent?.transports?.[0]?.id
    ?? "native";
}

export function selectedSessionTransport(
  agent: AgentDescriptor | undefined,
  transport: SessionTransport,
): AgentTransportDescriptor | undefined {
  return agent?.transports?.find((candidate) => candidate.id === transport);
}

/**
 * The reasoning efforts a *new* session may launch with, for one Agent, model
 * and transport.
 *
 * The per-model answer is the Agent's own, read from whatever that vendor
 * publishes: Claude and Codex report it per model row, Muse's provider catalog
 * carries it per model. Antigravity exposes only the complete model variants
 * actually offered for each family as effort choices. Only one rule is
 * still kept here, because its vendor publishes nothing to read it from: Grok
 * Build 1.0.5 reports `xhigh` in its catalog while `grok-4.5` does not accept
 * it.
 *
 * A transport's own list wins over the Agent's, because a composed product's
 * two transports do not have to agree.
 */
export function launchReasoningEfforts(
  agent: AgentDescriptor | undefined,
  model: string,
  transport?: SessionTransport,
): string[] {
  const transportDescriptor = agent?.transports?.find((candidate) => candidate.id === transport);
  const efforts = transportDescriptor?.reasoningEfforts ?? agent?.reasoningEfforts ?? [];
  // What this model itself accepts, when the Agent said. Claude reports
  // `supportedEffortLevels` per model and `haiku` reports none, so the union
  // above offered a launch the Agent then rejected -- reported from use as
  // "Agent run failed" on a combination the dialog had allowed. A model the
  // Agent said nothing about falls through to the rules below.
  const perModel = transportDescriptor?.modelReasoningEfforts ?? agent?.modelReasoningEfforts ?? [];
  const reported = perModel.find((entry) => entry.model === model);
  if (reported) return orderEffortScale(reported.efforts);
  if (agent?.id === "muse" || agent?.id === "antigravity") return [];
  return orderEffortScale(agent?.id === "grok" && model === "grok-4.5"
    ? efforts.filter((effort) => effort !== "xhigh")
    : efforts);
}

/** Explicitly send the selected transport whenever discovery declares one.
 * Even a single supported route must not replace a saved legacy identity. */
/**
 * The launch menu's model choices, each in the Agent's own words.
 *
 * The value stays the model ID the Agent launches. The name and description
 * are the ones its catalog gave: `opus[1m]` reads "Opus (1M context)" with
 * "Opus 5.5 with 1M context" beneath, where the bare ID named no version.
 * Words follow the same descriptor as the IDs, so a transport's catalog is
 * never labelled from another's.
 */
export type ModelChoice = SessionConfigChoice & { aliases?: string[] };

export function launchModelChoices(
  agent: AgentDescriptor | undefined,
  transport: AgentTransportDescriptor | undefined,
  current = "",
): ModelChoice[] {
  const source = transport ?? agent;
  return catalogModelChoices(source, current);
}

/** Phone, team and review menus share the same catalog words and order. */
export function catalogModelChoices(
  source: { models: readonly string[]; modelDetails?: readonly AgentModel[] } | undefined,
  current = "",
): ModelChoice[] {
  const details = source?.modelDetails ?? [];
  return (source?.models ?? []).map((model) => {
    const detail = details.find((candidate) => candidate.id === model);
    return {
      value: detail?.aliases?.includes(current) ? current : model,
      name: detail?.name ?? model,
      ...(detail?.description ? { description: detail.description } : {}),
      ...(detail?.aliases?.length ? { aliases: detail.aliases } : {}),
    };
  });
}

/** A native select has no second line. Keep vendor notices visible in it. */
export function modelSelectLabel(choice: { name: string; description?: string }): string {
  const description = choice.description?.trim();
  const notice = description?.split(" · ")[0];
  return notice && /^(Leaving Soon|Notice|Update\b)/i.test(notice)
    ? `${choice.name} · ${notice}`
    : choice.name;
}

export function transportMustBeChosen(agent: AgentDescriptor | undefined): boolean {
  return (agent?.transports?.length ?? 0) > 0;
}

/** The adapter describes its actual catalog evidence, including unknown data. */
export function museReasoningNotice(
  agent: AgentDescriptor["id"],
  options: SessionConfigOption[],
): string | undefined {
  return agent === "muse" ? options.find((option) => option.id === "reasoning_effort")?.description : undefined;
}

/**
 * Whether a Muse conversation runs as Contributor: the mode its host was
 * held to when it started, where Synchord held it (Muse 1.4.8), else Muse's
 * own setting (a plain model held off was shown as
 * Contributor from the setting alone).
 */
export function museRunsAsContributor(settings: SessionAgentSettings): boolean | undefined {
  return settings.conversationContributorMode ?? settings.contributorMode;
}

/**
 * What a Muse model's name adds while Muse's contributor mode is on: the
 * model runs as its Contributor version (Muse 1.4.6). Nothing for
 * a Contributor model chosen outright, whose name already says so, nor while
 * the mode is off or unread.
 */
export function museContributorNote(
  agent: AgentDescriptor["id"],
  contributorMode: boolean | undefined,
  options: SessionConfigOption[],
  label: string,
): string | undefined {
  if (agent !== "muse" || contributorMode !== true) return undefined;
  const model = options.find((option) => option.id === "model")?.currentValue;
  return typeof model === "string" && model.endsWith("-contributor") ? undefined : label;
}

/**
 * Routes whose conversations stay readable but never start again: the
 * service's `retired_transport_reason` names the same five.
 */
export function isRetiredRoute(agent: AgentKind, transport: SessionTransport): boolean {
  return (transport === "acp" && (agent === "codex" || agent === "claude" || agent === "antigravity"))
    || (transport === "native" && (agent === "muse" || agent === "antigravity"));
}

/** The three Agents that have had more than one route, and so name theirs. */
export function namesItsTransport(agent: AgentKind): boolean {
  return agent === "antigravity" || agent === "codex" || agent === "claude";
}

/** A conversation's route in a word, for a row's summary. */
export function sessionTransportTag(transport: SessionTransport | undefined): string {
  return transport === "acp" ? "ACP" : transport === "antigravity_server" ? "language server" : "native";
}

/**
 * A conversation's route by name. The native names are identifiers and stay
 * as they are; the ACP ones are the resource layer's.
 */
export function sessionTransportName(
  agent: AgentKind,
  transport: SessionTransport,
  copy: { officialAcp: string; officialAcpAdapter: string },
): string {
  if (transport === "acp") return agent === "antigravity" ? copy.officialAcp : copy.officialAcpAdapter;
  if (transport === "antigravity_server") return "Antigravity language server";
  return agent === "codex" ? "Codex app-server" : agent === "claude" ? "Claude Code stream JSON" : "Antigravity CLI";
}
