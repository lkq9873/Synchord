import { useId } from "react";

import { defaultSessionTransport, launchModelChoices, launchReasoningEfforts, modelSelectLabel, selectedSessionTransport } from "./agentTransports";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { TitleModelChoice } from "./generated/TitleModelChoice";
import type { TitleModels } from "./generated/TitleModels";
import type { UserSettings } from "./generated/UserSettings";
import { choiceText } from "./choiceText";
import { useLocale, useUiText } from "./locale";

/**
 * The two Agents that name none of their conversations, each with its own
 * switch (missing is on) and the model its one request uses.
 */
export const TITLED = [
  { agent: "codex", models: "codex", enabled: "generateSessionTitles", label: "generateTitles" },
  { agent: "muse", models: "muse", enabled: "generateMuseTitles", label: "generateMuseTitles" },
] as const satisfies ReadonlyArray<{ agent: AgentDescriptor["id"]; models: keyof TitleModels; enabled: keyof UserSettings; label: string }>;

/**
 * Settings → Agent → Codex or Muse Code, what Synchord does for it: a new
 * conversation is titled once, after its first turn, by a model of the
 * Agent's; the person may turn it off and choose the model and effort that
 * request uses. Nothing chosen is automatic: the Agent's least model at its
 * lowest effort, which is also what a chosen model the Agent no longer lists
 * falls to (agentd decides that and says so here). The model fields follow
 * the switch, in place under it.
 */
export function ConversationTitleRow({ agent, settings, connected, onUpdateSettings }: {
  agent: AgentDescriptor;
  settings: UserSettings;
  connected: boolean;
  onUpdateSettings: (settings: UserSettings) => Promise<void>;
}) {
  const text = useUiText();
  const locale = useLocale();
  const copy = text.customization;
  const titleId = useId();
  const entry = TITLED.find((each) => each.agent === agent.id);
  if (!entry) return null;
  const enabled = settings[entry.enabled] !== false;
  const transport = defaultSessionTransport(agent);
  const models = launchModelChoices(agent, selectedSessionTransport(agent, transport));
  const choice: TitleModelChoice = settings.titleModels?.[entry.models] ?? {};
  const model = choice.model;
  // A model the Agent stopped listing stays shown as what was chosen,
  // with what is used instead, rather than as a blank select.
  const listed = model !== undefined && models.some((item) => item.value === model || item.aliases?.includes(model));
  const efforts = model && listed ? launchReasoningEfforts(agent, model, transport) : [];
  const effort = choice.effort;
  // Reported whole, and replaced whole: the other Agent's choice goes back as it came.
  const choose = (next: TitleModelChoice | undefined) => void onUpdateSettings({ ...settings, titleModels: { ...settings.titleModels, [entry.models]: next } });
  return <li className="agent-page-row title-choice" data-kind="conversation_titles">
    <div className="agent-page-row-text">
      <strong id={titleId}>{copy[entry.label]}</strong>
      <span className="agent-page-row-detail">{copy.titlesHelpOf(agent.name)}</span>
      {enabled && <div className="title-model-fields">
        <label className="settings-field">{text.workbench.model}
          <select disabled={!connected} onChange={(event) => choose(event.target.value ? { model: event.target.value } : undefined)} value={model ?? ""}>
            <option value="">{copy.titleModelAuto}</option>
            {models.map((item) => <option key={item.value} value={item.value}>{modelSelectLabel(item)}</option>)}
            {model !== undefined && !listed && <option value={model}>{copy.titleChoiceGone(model)}</option>}
          </select>
        </label>
        {/* An effort is a model's: with none chosen there is nothing to choose it of. */}
        <label className="settings-field">{text.workbench.reasoningEffort}
          <select disabled={!connected || !model || !listed} onChange={(event) => choose({ model, ...(event.target.value ? { effort: event.target.value } : {}) })} value={effort ?? ""}>
            <option value="">{copy.titleEffortAuto}</option>
            {efforts.map((item) => <option key={item} value={item}>{choiceText(locale, item)}</option>)}
            {effort !== undefined && !efforts.includes(effort) && <option value={effort}>{copy.titleChoiceGone(effort)}</option>}
          </select>
        </label>
      </div>}
    </div>
    <div className="agent-page-row-control">
      <input aria-labelledby={titleId} checked={enabled} disabled={!connected} onChange={(event) => void onUpdateSettings({ ...settings, [entry.enabled]: event.target.checked })} type="checkbox" />
    </div>
  </li>;
}
