import { useState } from "react";

import type { SessionConfigOption } from "../generated/SessionConfigOption";
import { phoneSettings } from "../../../../packages/phone-client/conversationChoices";
import { Icon } from "../Icon";
import { modelSelectLabel } from "../agentTransports";
import { useLocale, useUiText } from "../locale";
import { useModalBehavior } from "../modalBehavior";
import { CommandId, refusalIn, type Gateway } from "./gateway";

export { currentConfigOptions, phoneSettings } from "../../../../packages/phone-client/conversationChoices";

function chosen(option: SessionConfigOption): string {
  return option.choices.find((choice) => choice.value === option.currentValue)?.name ?? String(option.currentValue);
}

/** "Model · effort" over the composer, which opens the sheet. */
export function SettingsChip({ options, onOpen }: { options: SessionConfigOption[]; onOpen: () => void }) {
  const text = useUiText().phone.session;
  const shown = phoneSettings(options);
  if (shown.length === 0) return null;
  return (
    <button aria-label={text.settings} className="phone-settings-chip" onClick={onOpen} type="button">
      <Icon name="sliders" size={13} />
      <span>{shown.map(chosen).join(" · ")}</span>
    </button>
  );
}

/** The conversation's model and effort, changed from the phone as the desktop's composer changes them. */
export function ConversationSettings({ sessionId, gateway, options, running, onChanged, onClose }: {
  sessionId: string;
  gateway: Pick<Gateway, "rpc">;
  options: SessionConfigOption[];
  /** A turn under way: the desktop changes nothing then either. */
  running: boolean;
  /** Read the conversation again once the Agent took the change. */
  onChanged: () => Promise<void>;
  onClose: () => void;
}) {
  const text = useUiText();
  const locale = useLocale();
  const words = text.phone.session;
  const dialogRef = useModalBehavior(true, onClose);
  const [busy, setBusy] = useState<string>();
  const [failed, setFailed] = useState<string>();
  const [command] = useState(() => new CommandId());

  async function change(option: SessionConfigOption, value: string) {
    if (value === option.currentValue) return;
    setBusy(option.id);
    setFailed(undefined);
    try {
      await command.run(gateway, "session.configure", { sessionId, configId: option.id, value });
      await onChanged();
    } catch (cause) {
      setFailed(refusalIn(locale, cause, words.outcomeUnknown));
    } finally {
      setBusy(undefined);
    }
  }

  return (
    <div className="dialog-backdrop phone-sheet-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="phone-conversation-settings" aria-modal="true" className="phone-sheet" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="phone-conversation-settings">{words.settings}</h2>
        {running && <p className="phone-muted">{words.settingsWhileRunning}</p>}
        {phoneSettings(options).map((option) => {
          const value = String(option.currentValue);
          const known = option.choices.some((choice) => choice.value === value);
          return (
            <label className="phone-field" key={option.id}>
              <span>{option.id === "model" ? text.workbench.model : text.workbench.reasoningEffort}</span>
              <select disabled={running || busy !== undefined || option.changeBehavior !== "live"} onChange={(event) => void change(option, event.target.value)} value={value}>
                {!known && <option value={value}>{value}</option>}
                {option.choices.map((choice) => <option key={choice.value} title={choice.description} value={choice.value}>{option.id === "model" ? modelSelectLabel(choice) : choice.name}</option>)}
              </select>
              {option.id === "model" && option.choices.find((choice) => choice.value === value)?.description && <small className="phone-muted">{option.choices.find((choice) => choice.value === value)?.description}</small>}
              {option.changeBehavior !== "live" && <small className="phone-muted">{words.settingsNewConversation}</small>}
            </label>
          );
        })}
        {failed && <p className="phone-error" role="alert">{failed}</p>}
        <button className="button primary phone-wide" onClick={onClose} type="button">{text.phone.settings.close}</button>
      </div>
    </div>
  );
}
