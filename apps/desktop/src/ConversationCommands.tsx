import { useId, useState } from "react";

import type { SessionCommand } from "./generated/SessionCommand";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { agentCommandDescription } from "./agentdText";
import { choiceText, localizedOptionChoice } from "./choiceText";
import { useLocale, useUiText } from "./locale";

/** Run only the owning conversation's commands, never inventory display names. */
export function ConversationCommands({ sessionId, commands, configOptions, busy, onRun }: {
  sessionId: string;
  commands: SessionCommand[];
  configOptions: SessionConfigOption[];
  busy: boolean;
  onRun: (sessionId: string, prompt: string) => void;
}) {
  const copy = useUiText().toolsExtensions;
  const locale = useLocale();
  const id = useId();
  const [selected, setSelected] = useState("");
  const [argument, setArgument] = useState("");
  const command = commands.find((item) => item.name === selected);
  const action = command?.action;
  const option = action?.type === "set_config_option"
    ? configOptions.find((item) => item.id === action.config_id) : undefined;
  const reason = action?.type === "unavailable" ? action.reason
    : action?.type === "set_config_option" && !option ? copy.configUnavailable
      : option?.changeBehavior === "new_session" ? copy.newConversationRequired : undefined;
  const argumentAllowed = Boolean(command?.inputHint || action?.type === "set_config_option" || action?.type === "prompt");
  const canRun = Boolean(command && !reason && !busy && (action?.type !== "set_config_option" || argument.trim()));

  return <section className="conversation-commands" aria-label={copy.conversationCommands}>
    <header><strong>{copy.conversationCommands}</strong></header>
    <p>{copy.commandResult}</p>
    {commands.length === 0 ? <p>{copy.noCommands}</p> : <form onSubmit={(event) => {
      event.preventDefault();
      if (canRun && command) onRun(sessionId, `/${command.name}${argumentAllowed && argument.trim() ? ` ${argument.trim()}` : ""}`);
    }}>
      <label htmlFor={`${id}-command`}>{copy.command}</label>
      <select id={`${id}-command`} disabled={busy} value={selected} onChange={(event) => { setSelected(event.target.value); setArgument(""); }}>
        <option value="">{copy.chooseCommand}</option>
        {commands.map((item) => <option key={item.name} value={item.name}>/{item.name}</option>)}
      </select>
      {command && <p>{agentCommandDescription(locale, command.description)}</p>}
      {argumentAllowed && !reason && <>
        <label htmlFor={`${id}-argument`}>{option ? choiceText(locale, option.name) : copy.arguments}</label>
        {option && option.choices.length > 0
          ? <select id={`${id}-argument`} disabled={busy} value={argument} onChange={(event) => setArgument(event.target.value)}>
            <option value="">{copy.chooseValue}</option>
            {option.choices.map((choice) => <option key={choice.value} value={choice.value}>{localizedOptionChoice(locale, option.id, choice).name}</option>)}
          </select>
          : <input id={`${id}-argument`} disabled={busy} value={argument} placeholder={command?.inputHint} onChange={(event) => setArgument(event.target.value)} />}
      </>}
      {reason && <p role="status">{reason}</p>}
      {busy && <p role="status">{copy.commandBusy}</p>}
      <button className="button secondary compact" type="submit" disabled={!canRun}>{copy.runCommand}</button>
    </form>}
  </section>;
}
