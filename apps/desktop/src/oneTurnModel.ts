import { versionedModelName } from "./ComposerConfigPicker";
import { resolveSlashCommand } from "./composerCommands";
import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

/**
 * One message on another model: `/model
 * <model> <message>` sends the message alone on that model, and the
 * conversation goes back to its own after it. `/model <model>` with nothing
 * after it still changes the conversation's model, as it always has.
 */
export interface OneTurnModel {
  /** The model's value in the conversation's model menu, sent as `modelForTurn`. */
  value: string;
  /** Its name as the model menu shows it ("Sonnet 5.5" where Claude Code says "Sonnet"). */
  name: string;
  /** What is sent: the words after the model. */
  prompt: string;
  /** The conversation's own model, named, that the next message goes back to. */
  current?: string;
  /** The model named is the conversation's own: the words go as a plain message. */
  sameAsCurrent: boolean;
  /** The conversation changes its model while it runs; one chosen only at its start takes no message of its own. */
  live: boolean;
}

/**
 * The typed text as one message on another model, or undefined. The model is
 * named by its value, the name its Agent gives it or the name the menu shows,
 * the longest that fits, so "Sonnet 5.5" with its space is found as well as
 * "sonnet". Only a model the
 * conversation changes while it runs can take one message (`live`); a model
 * chosen only when a conversation starts is found, to be refused in words.
 */
export function oneTurnModel(text: string, commands: SessionCommand[], options: SessionConfigOption[]): OneTurnModel | undefined {
  const resolved = resolveSlashCommand(text, commands);
  if (!resolved || resolved.command.action.type !== "set_config_option" || resolved.command.action.config_id !== "model") return undefined;
  const option = options.find((candidate) => candidate.id === "model");
  if (!option || option.choices.length === 0) return undefined;
  const argument = resolved.argument;
  let best: { value: string; name: string; length: number } | undefined;
  for (const choice of option.choices) {
    const shown = versionedModelName(choice.name, choice.description);
    for (const label of [choice.value, choice.name, shown]) {
      if (!label || (best && label.length <= best.length)) continue;
      if (argument.slice(0, label.length).toLocaleLowerCase() !== label.toLocaleLowerCase()) continue;
      if (!/\s/.test(argument.charAt(label.length))) continue;
      best = { value: choice.value, name: shown || choice.value, length: label.length };
    }
  }
  if (!best) return undefined;
  const prompt = argument.slice(best.length).trim();
  if (!prompt) return undefined;
  const currentValue = String(option.currentValue);
  const current = option.choices.find((choice) => choice.value === currentValue);
  return {
    value: best.value,
    name: best.name,
    prompt,
    ...(current || currentValue ? { current: (current && versionedModelName(current.name, current.description)) || currentValue } : {}),
    sameAsCurrent: best.value === currentValue,
    live: option.changeBehavior === "live",
  };
}
