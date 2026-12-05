import type { AgentDescriptor } from "../../../src/generated/AgentDescriptor";
import type { CreateSessionParams } from "../../../src/generated/CreateSessionParams";
import type { InspectSessionResponse } from "../../../src/generated/InspectSessionResponse";
import type { TurnAttachment } from "../../../src/generated/TurnAttachment";
import { defaultSessionTransport, launchReasoningEfforts, transportMustBeChosen } from "../../../src/agentTransports";
import { requiresDangerousConfigConfirmation } from "../../../src/dangerousConfig";
import { PHONE_IMAGE_LIMITS, type PhoneAgent, type PhoneCatalog } from "../../../src/phoneContract";
import { PhoneRpcFailure } from "./rpc";

/**
 * A new conversation, its model and effort, and images, from the phone: the desktop's own launch rules, checked here against what
 * the Agents and the computer's projects report, so the phone cannot start
 * an Agent somewhere the desktop never opened or with a choice it would not
 * offer. Nothing chosen means what the desktop sends when nothing is chosen:
 * the Agent's own default.
 */

function refused(message: string): never { throw new PhoneRpcFailure(-32602, message); }

/** One Agent on the transport the desktop would start it on. */
export function phoneAgent(agent: AgentDescriptor): PhoneAgent {
  const transport = transportMustBeChosen(agent) ? defaultSessionTransport(agent) : undefined;
  const route = agent.transports?.find((candidate) => candidate.id === transport);
  const capabilities = route?.capabilities ?? agent.capabilities;
  const permissionModes = capabilities.includes("launch_permission_mode") ? agent.permissionModes ?? [] : [];
  return {
    id: agent.id, name: agent.name, available: agent.available && (route?.available ?? true),
    ...(transport ? { transport } : {}),
    models: route?.models ?? agent.models,
    ...((route?.modelDetails ?? agent.modelDetails) ? { modelDetails: route?.modelDetails ?? agent.modelDetails } : {}),
    reasoningEfforts: route?.reasoningEfforts ?? agent.reasoningEfforts,
    ...((route?.modelReasoningEfforts ?? agent.modelReasoningEfforts) ? { modelReasoningEfforts: route?.modelReasoningEfforts ?? agent.modelReasoningEfforts } : {}),
    permissionModes,
    dangerousPermissionModes: permissionModes.map((mode) => mode.value).filter((value) => requiresDangerousConfigConfirmation(agent.id, "permission_mode", value)),
    launch: {
      model: capabilities.includes("model_selection"),
      reasoningEffort: capabilities.includes("reasoning_effort"),
      permissionMode: permissionModes.length > 0,
    },
  };
}

const text = (value: unknown, limit = 512): value is string => typeof value === "string" && value.length > 0
  && Buffer.byteLength(value) <= limit && !/[\p{Cc}\p{Cs}]/u.test(value);

/** A choice the phone may leave out; one it sends must be a plain word. */
function optional(value: unknown): string | undefined {
  if (value === undefined) return undefined;
  if (!text(value)) refused("Invalid parameters for this phone operation.");
  return value;
}

/** `session.create`'s parameters, or a refusal in the phone's terms. */
export function createSessionParams(p: Record<string, unknown>, catalog: PhoneCatalog, agents: AgentDescriptor[]): CreateSessionParams {
  if (!text(p.workspacePath, 4096) || !catalog.projects.some((project) => project.workspacePath === p.workspacePath)) {
    refused("Start a conversation in a project the desktop already has.");
  }
  const agent = agents.find((candidate) => candidate.id === p.agent);
  if (!agent) refused("That Agent is not on this computer.");
  const offered = phoneAgent(agent);
  if (!offered.available) refused(`${agent.name} is not available on this computer. Check it on the desktop.`);
  const model = optional(p.model);
  if (model !== undefined) {
    if (!offered.launch.model) refused(`${agent.name} does not take a model chosen here.`);
    if (offered.models.length > 0 && agent.id !== "muse" && !offered.models.includes(model)
      && !offered.modelDetails?.some((row) => row.aliases?.includes(model))) refused(`${agent.name} does not offer ${model}.`);
  }
  const effort = optional(p.reasoningEffort);
  if (effort !== undefined && (!offered.launch.reasoningEffort || !launchReasoningEfforts(agent, model ?? "", offered.transport).includes(effort))) {
    refused(`${agent.name} does not take that reasoning effort${model ? ` with ${model}` : ""}.`);
  }
  const mode = optional(p.permissionMode);
  if (mode !== undefined) {
    if (!offered.permissionModes.some((choice) => choice.value === mode)) refused(`${agent.name} has no such approval mode.`);
    if (offered.dangerousPermissionModes.includes(mode) && p.acknowledged !== true) refused("This approval mode lets the Agent act without asking; confirm it first.");
  }
  if (p.acknowledged !== undefined && typeof p.acknowledged !== "boolean") refused("Invalid parameters for this phone operation.");
  return {
    workspacePath: p.workspacePath as string, agent: agent.id,
    ...(model ? { model } : {}), ...(effort ? { reasoningEffort: effort } : {}),
    ...(mode ? { permissionMode: mode } : {}), ...(offered.transport ? { transport: offered.transport } : {}),
  };
}

/** A model or effort the conversation offers now, changeable in place. */
export function configureChoice(view: InspectSessionResponse, configId: unknown, value: unknown): { configId: string; value: string } {
  if (configId !== "model" && configId !== "reasoning_effort") refused("Only the model and the reasoning effort change from the phone.");
  const chosen = optional(value);
  if (chosen === undefined) refused("Invalid parameters for this phone operation.");
  const option = view.snapshot.configOptions.find((candidate) => candidate.id === configId);
  if (!option) refused("This conversation's Agent does not offer that setting.");
  if (option.changeBehavior !== "live") refused("This setting takes a new conversation. Start one with it instead.");
  if (option.choices.length > 0 && !option.choices.some((choice) => choice.value === chosen)) refused("This conversation does not offer that choice.");
  return { configId, value: chosen };
}

/** Images for a turn, within the desktop's own limits; anything else is refused. */
export function imageAttachments(value: unknown): TurnAttachment[] {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > PHONE_IMAGE_LIMITS.count) refused(`A turn takes at most ${PHONE_IMAGE_LIMITS.count} images.`);
  let total = 0;
  return value.map((item) => {
    if (!item || typeof item !== "object" || Array.isArray(item)
      || Object.keys(item).some((key) => !["type", "name", "media_type", "data_base64"].includes(key))) refused("Invalid image.");
    const image = item as Record<string, unknown>;
    if (image.type !== "image" || !text(image.name, 255) || /[\\/]/.test(image.name as string)
      || !(PHONE_IMAGE_LIMITS.types as readonly unknown[]).includes(image.media_type)
      || typeof image.data_base64 !== "string" || !/^[A-Za-z0-9+/]*={0,2}$/.test(image.data_base64) || image.data_base64.length % 4 !== 0) {
      refused("Invalid image.");
    }
    const bytes = (image.data_base64 as string).length / 4 * 3 - ((image.data_base64 as string).match(/=*$/)?.[0].length ?? 0);
    if (bytes === 0 || bytes > PHONE_IMAGE_LIMITS.imageBytes) refused(`${image.name as string} exceeds the 4 MiB image limit.`);
    total += bytes;
    if (total > PHONE_IMAGE_LIMITS.totalBytes) refused("Images exceed the 8 MiB total limit.");
    return { type: "image", name: image.name as string, media_type: image.media_type as string, data_base64: image.data_base64 as string };
  });
}
