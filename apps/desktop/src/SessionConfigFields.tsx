import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionConfigValue } from "./generated/SessionConfigValue";
import { useUiText } from "./locale";

export function SessionConfigFields({ changing, disabled, onChange, options }: {
  changing?: string;
  disabled: boolean;
  onChange: (configId: string, value: SessionConfigValue) => void;
  options: SessionConfigOption[];
}) {
  const uiText = useUiText();
  return options.map((option) => {
    const requiresNewSession = option.changeBehavior === "new_session";
    const selectedChoice = option.choices.find((choice) => choice.value === option.currentValue);
    const fieldDisabled = disabled || Boolean(changing) || requiresNewSession;
    const title = requiresNewSession
      ? `${option.description ?? option.name} (${uiText.daily.newSessionOnly})`
      : option.description;
    return (
      <label className="compact-field session-config-field" key={option.id} title={title}>
        <span>
          {option.name}
          {requiresNewSession && <small className="config-behavior">{uiText.daily.newSessionOnly}</small>}
        </span>
        {typeof option.currentValue === "boolean" ? (
          <select
            aria-label={option.name}
            disabled={fieldDisabled}
            onChange={(event) => onChange(option.id, event.target.value === "true")}
            value={String(option.currentValue)}
          >
            <option value="true">{uiText.common.on}</option>
            <option value="false">{uiText.common.off}</option>
          </select>
        ) : option.choices.length === 0 ? (
          <input
            aria-label={option.name}
            defaultValue={option.currentValue}
            disabled={fieldDisabled}
            key={`${option.id}:${option.currentValue}`}
            onBlur={(event) => {
              if (event.target.value !== option.currentValue) onChange(option.id, event.target.value);
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter") event.currentTarget.blur();
            }}
            placeholder={uiText.workbench.configValuePlaceholder}
          />
        ) : (
          <select
            aria-label={option.name}
            disabled={fieldDisabled}
            onChange={(event) => onChange(option.id, event.target.value)}
            value={option.currentValue}
          >
            {option.choices.map((choice) => <option key={choice.value} value={choice.value}>{choice.name}</option>)}
          </select>
        )}
        {selectedChoice?.description && <small className="config-choice-description">{selectedChoice.description}</small>}
        {changing === option.id && <small className="config-status">{uiText.common.applying}</small>}
      </label>
    );
  });
}
