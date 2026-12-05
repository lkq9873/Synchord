import { appendPromptFirstWords } from "./AppendPromptDialog";
import { Icon } from "./Icon";
import { toolLimitCount, toolLimitWords, type ToolLimitAgent } from "./ToolLimitsDialog";
import { localizedOptions } from "./choiceText";
import { useLocale, useUiText } from "./locale";

import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionToolRestrictions } from "./generated/SessionToolRestrictions";

/** Claude Code's agent for a conversation, in its catalog. */
export const AGENT_OPTION = "agent_variant";
/** Grok Build's agent profile, its own id for the same choice. */
export const PROFILE_OPTION = "agent_profile";
/** Claude Code's output style, a row of the model menu: a conversation changes it for its next message. */
export const STYLE_OPTION = "output_style";

/** The agent a conversation began with, where it is not its Agent's own default: Claude Code's or Antigravity's agent, Grok Build's profile. */
export function chosenAgent(options: readonly SessionConfigOption[]): { name: string; description?: string } | undefined {
  const option = options.find((candidate) => candidate.id === AGENT_OPTION || candidate.id === PROFILE_OPTION);
  if (!option || option.currentValue === "" || option.currentValue === "default") return undefined;
  const choice = option.choices.find((candidate) => candidate.value === option.currentValue);
  return { name: choice?.name ?? String(option.currentValue), description: choice?.description ?? undefined };
}

/**
 * The options of a choice an Agent starts with, in the block beside its row
 * in the Agent menu's panel: one line each,
 * what an option is in its tooltip, as the model menu's models. The row it opens from names the choice.
 * Like the Agent, the folder and the branch, these are settled once the
 * conversation begins, so they are not offered
 * in a conversation, and a new one starts on the defaults again.
 */

/**
 * Claude Code's or Antigravity's agent, or Grok Build's agent profile, for a
 * new conversation: the folder's agents, read when the menu opens.
 */
export function StartAgentChoices({ agentName, option, loading, error, onChoose, onRetry }: {
  /** The Agent whose agents these are, for the list's name. */
  agentName: string;
  option: SessionConfigOption | undefined;
  loading: boolean;
  /** Why the folder's agents could not be read; the conversation still starts without one. */
  error?: string;
  onChoose: (value: string) => void;
  onRetry: () => void;
}) {
  const text = useUiText().workbench;
  const locale = useLocale();
  const shown = option ? localizedOptions(locale, [option])[0] : undefined;
  return <>
    {loading && <p className="agent-picker-beside-note">{text.readingAgentChoices}</p>}
    {error && <>
      <p className="agent-picker-beside-note failure" role="alert">{error}</p>
      <button className="button secondary compact agent-picker-beside-retry" onClick={onRetry} type="button">{text.readStartChoicesAgain}</button>
    </>}
    {shown && !loading && <div aria-label={text.agentsOf(agentName)} className="agent-picker-beside-list" role="listbox">
      {shown.choices.map((choice) => {
        const value = String(choice.value);
        return besideRow(choice.value === shown.currentValue, value === "" ? text.defaultAgent : choice.name, choice.description ?? undefined, () => onChoose(value), false, value);
      })}
    </div>}
  </>;
}

/**
 * Grok Build's web search, which its process is started with or without.
 */
export function WebSearchChoices({ on, onChoose }: { on: boolean; onChoose: (on: boolean) => void }) {
  const text = useUiText().workbench;
  return <div aria-label={text.webSearch} className="agent-picker-beside-list" role="listbox">
    {besideRow(on, text.webSearchOn, text.webSearchOnAbout, () => onChoose(true))}
    {besideRow(!on, text.webSearchOff, text.webSearchOffAbout, () => onChoose(false))}
  </div>;
}

/**
 * Muse Code's Contributor switch: chosen only as a conversation starts, since
 * a later switch would hand the earlier history to the Contributor side on
 * resume (measured on 1.4.24). Unchosen, Muse Code's own setting decides, as
 * a conversation begun from its terminal.
 */
export function MuseStartChoices({ contributor, onChoose }: {
  /** On, off, or Muse Code's own setting. */
  contributor: boolean | undefined;
  onChoose: (contributor: boolean | undefined) => void;
}) {
  const text = useUiText().workbench;
  return <div aria-label={text.contributor} className="agent-picker-beside-list" role="listbox">
    {besideRow(contributor === undefined, text.contributorDefault, text.contributorDefaultAbout, () => onChoose(undefined))}
    {besideRow(contributor === true, text.contributorOn, text.contributorOnAbout, () => onChoose(true))}
    {besideRow(contributor === false, text.contributorOff, text.contributorOffAbout, () => onChoose(false))}
  </div>;
}

/** An option on one line, what it is in its tooltip. */
const besideRow = (chosen: boolean, name: string, about: string | undefined, onChoose: () => void, disabled = false, key = name) =>
  <button aria-selected={chosen} disabled={disabled} key={key} onClick={onChoose} role="option" title={about ? `${name}\n${about}` : undefined} type="button">
    <span><strong>{name}</strong></span>
    {chosen && <Icon name="check" size={14} />}
  </button>;

/**
 * A plugin directory for a new conversation: Grok Build's, and Claude Code's.
 * The folder dialog opens from it, then the dialog that says what it trusts.
 */
export function PluginDirChoices({ pluginDir, pluginDirName, picking, failure, onChoose, onRemove }: {
  pluginDir?: string;
  /** The chosen folder's name. */
  pluginDirName?: string;
  picking: boolean;
  failure?: string;
  onChoose: () => void;
  onRemove: () => void;
}) {
  const text = useUiText().workbench;
  return <>
    <div aria-label={text.pluginDir} className="agent-picker-beside-list" role="listbox">
      {besideRow(!pluginDir, text.noPluginDir, undefined, onRemove)}
      {pluginDir && pluginDirName && besideRow(true, pluginDirName, pluginDir, () => undefined)}
      {besideRow(false, picking ? text.choosingPluginDir : text.choosePluginDir, text.choosePluginDirAbout, onChoose, picking)}
    </div>
    {failure && <p className="agent-picker-beside-note failure" role="alert">{failure}</p>}
  </>;
}

/**
 * Which tools a new conversation's Agent may use: all of them, or the ones limited in a dialog,
 * the row then saying how many, which in its tooltip. Each Agent's whose
 * service takes limits (TOOL_LIMIT_AGENTS).
 */
export function ToolLimitChoices({ agent, claudeTools, limits, onAll, onLimit }: {
  agent: ToolLimitAgent;
  /** Claude Code's built-in tools as its installed version reports them. */
  claudeTools?: readonly string[];
  limits?: SessionToolRestrictions;
  onAll: () => void;
  onLimit: () => void;
}) {
  const words = useUiText().toolLimits;
  const count = toolLimitCount(agent, limits, claudeTools);
  const which = toolLimitWords(agent, limits, words, claudeTools).join(" · ");
  return <div aria-label={words.heading} className="agent-picker-beside-list" role="listbox">
    {besideRow(count === 0, words.all, undefined, onAll)}
    {besideRow(count > 0, count > 0 ? words.limited(count) : words.limit, count > 0 ? which : words.about[agent], onLimit)}
  </div>;
}

/**
 * Words added after the Agent's own system prompt for a new conversation: none, or the ones written, whose first words are
 * the option that changes them; they are written in a dialog.
 */
export function AppendPromptChoices({ agentName, prompt, onWrite, onRemove }: {
  agentName: string;
  prompt?: string;
  onWrite: () => void;
  onRemove: () => void;
}) {
  const text = useUiText().workbench;
  return <div aria-label={text.appendPrompt} className="agent-picker-beside-list" role="listbox">
    {besideRow(!prompt, text.noAppendPrompt, undefined, onRemove)}
    {prompt
      ? besideRow(true, appendPromptFirstWords(prompt), text.changeAppendPrompt, onWrite)
      : besideRow(false, text.writeAppendPrompt, text.writeAppendPromptAbout(agentName), onWrite)}
  </div>;
}
