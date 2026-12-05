import { useCallback, useEffect, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { Icon } from "./Icon";
import { localizedOptions, sandboxUnavailableNote } from "./choiceText";
import { useLocale, useUiText } from "./locale";
import { useDismissablePopover } from "./useDismissablePopover";
import { effortLevels, effortMaxed, isUltraEffort, ultraRunsAt } from "./effortScale";
import { orchestratorTaken } from "./orchestratorPair";
import { useBesidePopoverPosition, useComposerPopoverPosition } from "./useComposerPopoverPosition";

import type { SessionConfigChoice } from "./generated/SessionConfigChoice";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import type { SessionConfigValue } from "./generated/SessionConfigValue";

/**
 * What the model menu holds: the model, its effort, and each Agent's own
 * options a conversation can change as it goes -- Codex's and Claude Code's
 * fast mode, Grok Build's context window, Claude Code's output style and its
 * Ultracode (after Claude's desktop app: one menu,
 * the same on the start page and in a conversation, and under the box every
 * Agent has the same three: its approval mode, 协作 and this).
 */
/** Antigravity's Orchestrator on 2.34.0+: the models that plan and carry out, each with its effort. */
const ORCHESTRATOR_IDS = ["orchestrator_plan_model", "orchestrator_plan_effort", "orchestrator_execution_model", "orchestrator_execution_effort"] as const;
/** Claude Code's advisor and auto-compact window for one conversation (2.1.329). */
const CLAUDE_TURN_IDS = ["advisor", "auto_compact_window"] as const;
const COMPOSER_CONFIG_IDS = new Set<string>(["model", "reasoning_effort", "ultracode", "fast_mode", "context_window", "output_style", ...ORCHESTRATOR_IDS, ...CLAUDE_TURN_IDS]);
/** The Agent's own rows under the effort, in this order. */
const OWN_OPTION_IDS = [...ORCHESTRATOR_IDS, "fast_mode", "context_window", "output_style", ...CLAUDE_TURN_IDS] as const;
// Grok Build's `approval` is its live ask/auto beside the sandbox it launched
// with; it belongs on the permission control, not in a second row.
const COMPOSER_MODE_IDS = new Set(["mode", "permission_mode", "collaboration_mode", "approval", "agent_variant", "agent_profile"]);
/**
 * Claude Code's own agent and output style, Antigravity's agent and Grok
 * Build's profile: not among the modes. The agent is chosen beside its Agent
 * in the start page's Agent menu, and is settled once the conversation
 * begins; the style is one of the model menu's rows.
 */
export const AGENT_CHOICE_IDS: ReadonlySet<string> = new Set(["agent_variant", "agent_profile", "output_style"]);

/** Options that name themselves and say what they are, rather than "Approval mode". */
const SELF_NAMED_MODES = new Set(["approval", "permission_profile"]);

export function composerConfigOptions(options: SessionConfigOption[]): SessionConfigOption[] {
  return options.filter((option) => COMPOSER_CONFIG_IDS.has(option.id));
}

export function nonComposerConfigOptions(options: SessionConfigOption[]): SessionConfigOption[] {
  return options.filter((option) => !COMPOSER_CONFIG_IDS.has(option.id) && !isComposerModeOption(option));
}

function isComposerModeOption(option: SessionConfigOption): boolean {
  return !COMPOSER_CONFIG_IDS.has(option.id)
    && (COMPOSER_MODE_IDS.has(option.id) || option.category === "mode")
    && typeof option.currentValue === "string"
    && option.choices.length > 0;
}

export function composerModeOptions(options: SessionConfigOption[]): SessionConfigOption[] {
  return options.filter(isComposerModeOption);
}

/**
 * What the closed mode control says.
 *
 * It used to join every mode dimension with " · " into a 180px box. Codex
 * advertises two, and its own wording for one of them is "Agent (full access)"
 * -- so the label was always ellipsised to the first mode plus a stub, paying
 * full width to show nothing, and the wrapped control row pushed Send onto its
 * own line. Reported from use, with a screenshot.
 *
 * The mode that carries the tone leads, because that is the one the colour is
 * about; the rest become a count. The full list stays in the tooltip and the
 * popover, so nothing is hidden -- only the width is.
 */
export function composerModeSummary(options: SessionConfigOption[]): { label: string; extra: string; title: string } {
  const title = options.map((option) => `${option.name}: ${valueLabel(option)}`).join(" · ");
  if (options.length === 0) return { label: "", extra: "", title };
  const lead = options.find((option) => modeTone(option.currentValue) === "danger")
    ?? options.find((option) => modeTone(option.currentValue) === "warning")
    ?? options[0];
  const rest = options.length - 1;
  // `extra` is rendered outside the ellipsised span. Inside it, a narrow
  // composer eats the count along with the tail of the label, which is the
  // half that says there is anything more to see.
  return { label: valueLabel(lead), extra: rest > 0 ? `+${rest}` : "", title };
}

function valueLabel(option: SessionConfigOption): string {
  if (typeof option.currentValue !== "string") return String(option.currentValue);
  return option.choices.find((choice) => choice.value === option.currentValue)?.name
    ?? (option.currentValue || "Agent default");
}

/**
 * A model's name with its version, where its Agent puts the version in what it
 * says of it: Claude Code names its models "Opus" and "Sonnet" and begins
 * their descriptions with "Opus 5.5 · …", and its own desktop app says
 * "Opus 5.5".
 */
export function versionedModelName(name: string, description?: string | null): string {
  const lead = description?.split(" · ")[0]?.trim();
  return lead && lead.startsWith(`${name} `) && /^\d+(\.\d+)*$/.test(lead.slice(name.length + 1)) ? lead : name;
}

/** An Ultra the effort can be switched to: Claude Code's own `ultracode`, or Codex's Ultra among its efforts. */
interface UltraSwitch {
  name: string;
  about: string;
  on: boolean;
  /** Turns it on or off; undefined while it cannot be changed. */
  toggle: () => void;
}

/**
 * The model, its effort and the Agent's own options in one control under the
 * composer (from their picture of Claude's desktop
 * app): the models with the chosen one ticked; the effort as a row whose
 * tiers open beside the menu, each listed (the slider is gone), with an
 * Ultra's switch under them; then the Agent's own options, a switch where it
 * is one and otherwise a row whose choices open beside it.
 */
/**
 * Codex's fast mode once the model also offers Ultrafast: a choice of tiers
 * beside the menu, not a switch (Ultrafast where the plan has it: "做成能支持就出现的").
 */
function speedTiers(option: SessionConfigOption): boolean {
  return option.id === "fast_mode" && option.choices.some((choice) => choice.value === "ultrafast");
}

export function ComposerConfigPicker({ changing, disabled, modelNote, notice, onChange, onNewSession, options, onRefresh, refreshing, openRequest, openTarget }: {
  changing?: string;
  disabled: boolean;
  /** Changes when a `/model` or `/effort` without a value asks for the menu. */
  openRequest?: number;
  /** The option that command was about: the menu opens with its choices. */
  openTarget?: string;
  notice?: string;
  /** Said after the model's name: the version it runs as (Muse's contributor mode). */
  modelNote?: string;
  onChange: (configId: string, value: SessionConfigValue) => void;
  onNewSession: (configId?: string, value?: SessionConfigValue) => void;
  options: SessionConfigOption[];
  onRefresh?: () => void;
  refreshing?: boolean;
}) {
  const text = useUiText();
  const locale = useLocale();
  const copy = text.daily;
  const words = text.effortExtra;
  const visible = composerConfigOptions(localizedOptions(locale, options));
  if (visible.length === 0) return null;
  const model = visible.find((option) => option.id === "model");
  const effort = visible.find((option) => option.id === "reasoning_effort");
  const fast = visible.find((option) => option.id === "fast_mode");
  // The bolt for either tier, named as the tier is.
  const fastOn = fast?.currentValue === "on" || fast?.currentValue === "ultrafast";
  const fastName = fast?.currentValue === "ultrafast" ? fast.choices.find((choice) => choice.value === "ultrafast")?.name ?? copy.fastOn : copy.fastOn;
  // A model with no effort levels has no tiers to show; its notice says so.
  const scaled = effort && (effort.choices.length > 0 || effort.currentValue !== "") ? effort : undefined;
  const levels = scaled ? effortLevels(scaled.choices) : [];
  const locked = disabled || Boolean(changing);
  const apply = (option: SessionConfigOption, value: string) => {
    if (locked || value === option.currentValue) return;
    if (option.changeBehavior === "new_session") onNewSession(option.id, value);
    else onChange(option.id, value);
  };
  // Claude Code's Ultracode (2.1.329: any effort) is its own option; Codex's Ultra is an effort.
  const ownUltra = visible.find((option) => option.id === "ultracode");
  const effortUltra = scaled?.choices.find((choice) => isUltraEffort(choice.value));
  const effortValue = scaled ? String(scaled.currentValue) : "";
  const ultra: UltraSwitch | undefined = ownUltra ? {
    name: ownUltra.name, about: words.ultraAbout.ultracode ?? ownUltra.description ?? "", on: ownUltra.currentValue === "on",
    toggle: () => apply(ownUltra, ownUltra.currentValue === "on" ? "off" : "on"),
  } : scaled && effortUltra ? {
    name: effortUltra.name, about: words.ultraAbout[effortUltra.value] ?? effortUltra.description ?? "", on: effortValue === effortUltra.value,
    toggle: () => {
      const next = effortValue === effortUltra.value ? ultraRunsAt(levels, effortUltra.value)?.value : effortUltra.value;
      if (next !== undefined) apply(scaled, next);
    },
  } : undefined;
  // The tier the effort stands at: an Ultra of Codex's runs at its top one.
  const standing = scaled && effortUltra && effortValue === effortUltra.value ? ultraRunsAt(levels, effortValue)?.value ?? effortValue : effortValue;
  const chosenModel = model?.choices.find((choice) => choice.value === model.currentValue);
  const modelName = model && (model.currentValue === "" ? copy.defaultModel : chosenModel ? versionedModelName(chosenModel.name, chosenModel.description) : valueLabel(model));
  const modelLabel = model ? `${modelName}${modelNote ? ` · ${modelNote}` : ""}` : undefined;
  const effortLabel = scaled ? standing === "" ? copy.defaultEffort : scaled.choices.find((choice) => choice.value === standing)?.name ?? standing : undefined;
  const maxed = Boolean(scaled && (effortMaxed(scaled.choices, effortValue) || (ultra?.on && levels.at(-1)?.value === standing)));
  const own = OWN_OPTION_IDS.map((id) => visible.find((option) => option.id === id))
    // Grok Build's context window is a choice only where its model offers more than one.
    .filter((option): option is SessionConfigOption => option !== undefined && (option.id !== "context_window" || option.choices.length > 1))
    // An advisor is a model, named as the model list names it.
    .map((option) => option.id === "advisor"
      ? { ...option, choices: option.choices.map((choice) => choice.value === "off" ? choice : { ...choice, name: versionedModelName(choice.name, choice.description) }) }
      : option);
  const named = own.find((option) => option.id !== "fast_mode");
  return <ModelMenu changing={changing} label={text.workbench.modelAndEffort} locked={locked} disabled={disabled} openRequest={openRequest} openTarget={openTarget}
    trigger={<>
      {fastOn && <span aria-label={fastName} className="composer-config-fast" role="img" title={fastName}><Icon name="bolt" size={13} /></span>}
      {modelLabel !== undefined && <span className="composer-config-model">{modelLabel}</span>}
      {effortLabel !== undefined && <span className="composer-config-effort">{effortLabel}{maxed && <Icon name="flame" size={12} />}{ultra?.on && <>{effortLabel ? " · " : ""}<span className="effort-ultra">{ultra.name}</span></>}</span>}
      {/* Without a model or an effort to name, another option's value; fast mode's own name only where it is all
          there is (the bolt says whether it is on). */}
      {modelLabel === undefined && effortLabel === undefined && (named ? <span>{named.choices.find((choice) => choice.value === named.currentValue)?.name ?? named.name}</span>
        : fast && <span>{fast.name}</span>)}
    </>}
    model={model} effort={scaled} effortStanding={standing} levels={levels} maxed={maxed} ultra={ultra} own={own} notice={notice}
    onApply={apply} onRefresh={onRefresh} refreshing={refreshing} />;
}

/** How long another row is pointed at before it takes the panel away: the way to the panel can cross it. */
const PANEL_GRACE_MS = 250;
/** How long a model's change may take to begin before the menu closes as after any choice. */
const FOLLOW_UP_WAIT_MS = 4000;
const MENU_WIDTH = 288;
const PANEL_WIDTH = 272;

/** The rows a menu or its panel moves among with the arrow keys, Home and End. */
function moveAmongRows(list: HTMLElement, key: string) {
  const rows = Array.from(list.querySelectorAll<HTMLButtonElement>("[data-menu-row]:not(:disabled)"));
  const index = rows.indexOf(document.activeElement as HTMLButtonElement);
  const next = key === "Home" ? 0 : key === "End" ? rows.length - 1 : (index + (key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length;
  rows[next]?.focus();
}

/**
 * A choice's row: its name and what it is, ticked when chosen, a badge after
 * the name where one is due. One that cannot be chosen is greyed, and says
 * why in its row.
 */
function ChoiceRow({ choice, chosen, disabled, badge, oneLine, why, onChoose, onPoint }: { choice: SessionConfigChoice; chosen: boolean; disabled: boolean; badge?: ReactNode; oneLine?: boolean; why?: string; onChoose: () => void; onPoint?: (byPointer: boolean) => void }) {
  return <button aria-selected={chosen} className={`model-menu-row${chosen ? " chosen" : ""}`} data-menu-row="" disabled={disabled || Boolean(why)} onClick={onChoose} role="option"
    onFocus={onPoint && (() => onPoint(false))} onMouseEnter={onPoint && (() => onPoint(true))}
    title={choice.description ? `${choice.name}\n${choice.description}` : undefined} type="button">
    <span className="model-menu-copy"><strong>{choice.name}{badge}</strong>{why ? <small className="model-menu-held">{why}</small> : choice.description && !oneLine && <small>{choice.description}</small>}</span>
    <span aria-hidden="true" className="model-menu-check">{chosen && <Icon name="check" size={15} />}</span>
  </button>;
}

/** A switch's row: its name and what it does, the switch at the end. */
function SwitchRow({ id, name, about, on, disabled, tone, onToggle, onPoint }: { id?: string; name: string; about?: string; on: boolean; disabled: boolean; tone?: "ultra"; onToggle: () => void; onPoint?: (byPointer: boolean) => void }) {
  return <div className={`model-menu-switch-row${on ? " on" : ""}${tone ? ` ${tone}` : ""}`} onFocus={onPoint && (() => onPoint(false))} onMouseEnter={onPoint && (() => onPoint(true))}>
    <span className="model-menu-copy"><strong>{name}</strong>{about && <small>{about}</small>}</span>
    <button aria-checked={on} aria-label={name} className={`reasoning-switch${on ? " on" : ""}`} data-menu-row="" data-option={id} disabled={disabled} onClick={onToggle} role="switch" type="button" />
  </div>;
}

/** The control and what it opens: the menu above the composer and, beside it, the panel of the row pointed at. */
function ModelMenu({ changing, disabled, effort, effortStanding, label, levels, locked, maxed, model, notice, onApply, onRefresh, openRequest, openTarget, own, refreshing, trigger, ultra }: {
  changing?: string;
  disabled: boolean;
  effort?: SessionConfigOption;
  effortStanding: string;
  label: string;
  levels: SessionConfigChoice[];
  locked: boolean;
  /** At full: the top tier, or Codex's Ultra that runs there. */
  maxed: boolean;
  model?: SessionConfigOption;
  notice?: string;
  onApply: (option: SessionConfigOption, value: string) => void;
  onRefresh?: () => void;
  openRequest?: number;
  openTarget?: string;
  own: SessionConfigOption[];
  refreshing?: boolean;
  trigger: ReactNode;
  ultra?: UltraSwitch;
}) {
  const text = useUiText();
  const copy = text.daily;
  const words = text.effortExtra;
  const [open, setOpen] = useState(false);
  // The row whose choices are beside the menu: "reasoning_effort" or an option of the Agent's own.
  const [panel, setPanel] = useState<string>();
  const [enterPanel, setEnterPanel] = useState(false);
  // A model's choice waiting for its rows: the model it was, the rows then, and whether its change has begun.
  const [followUp, setFollowUp] = useState<{ from: string; before: string[]; applying: boolean }>();
  const grace = useRef<number | undefined>(undefined);
  const container = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const menuStyle = useComposerPopoverPosition(container, open, MENU_WIDTH);
  const panelOption = panel === "reasoning_effort" ? effort : own.find((option) => option.id === panel);
  const panelShown = open && panelOption !== undefined;
  const panelStyle = useBesidePopoverPosition(container, menuStyle, panelShown, PANEL_WIDTH);
  // The panel's side: the key that leads into it points that way.
  const panelOnLeft = typeof panelStyle?.left === "number" && typeof menuStyle?.left === "number" && panelStyle.left < menuStyle.left;
  const close = useCallback(() => { window.clearTimeout(grace.current); setOpen(false); setPanel(undefined); setFollowUp(undefined); }, []);
  const done = () => { close(); container.current?.querySelector<HTMLButtonElement>(".composer-config-trigger")?.focus(); };
  useDismissablePopover(container, open, close);
  useEffect(() => () => window.clearTimeout(grace.current), []);
  // A command's request opens the menu, with the effort's tiers beside it for `/effort`.
  useEffect(() => {
    if (!openRequest) return;
    setOpen(true);
    if (openTarget && openTarget !== "model") { setPanel(openTarget); setEnterPanel(true); } else setPanel(undefined);
  }, [openRequest, openTarget]);
  // Opened, the focus is on the chosen model, or the first row.
  useEffect(() => {
    if (!open || enterPanel) return;
    const menu = menuRef.current;
    (menu?.querySelector<HTMLElement>('[data-menu-row][aria-selected="true"]:not(:disabled)') ?? menu?.querySelector<HTMLElement>("[data-menu-row]:not(:disabled)"))?.focus();
    // Only as it opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
  useEffect(() => {
    if (!enterPanel || !panelShown) return;
    setEnterPanel(false);
    const element = panelRef.current;
    (element?.querySelector<HTMLElement>('[data-menu-row][aria-selected="true"]:not(:disabled)') ?? element?.querySelector<HTMLElement>("[data-menu-row]:not(:disabled)"))?.focus();
  }, [enterPanel, panelShown]);
  const point = (id: string | undefined, byPointer: boolean) => {
    window.clearTimeout(grace.current);
    if (!byPointer || id !== undefined || panel === undefined) setPanel(id);
    else grace.current = window.setTimeout(() => setPanel(undefined), PANEL_GRACE_MS);
  };
  const choose = (option: SessionConfigOption, value: string) => { onApply(option, value); done(); };
  // A model that brings rows the last one had not -- Antigravity's
  // Orchestrator with its plan and execution models, an effort, Grok Build's
  // context window -- keeps the menu open on the first of them, so they are
  // chosen here rather than after opening the menu again. Which rows it has is known once its options arrive: at once
  // on the start page, after the change in a conversation. One with the same
  // rows closes the menu, as any other choice does.
  const rows = [...(effort && levels.length > 0 ? ["reasoning_effort"] : []), ...(ultra ? ["ultra"] : []), ...own.map((option) => option.id)];
  const rowKey = rows.join(" ");
  const chooseModel = (option: SessionConfigOption, value: string) => {
    if (locked || value === option.currentValue || option.changeBehavior === "new_session") { choose(option, value); return; }
    onApply(option, value);
    setFollowUp({ from: String(option.currentValue), before: rows, applying: false });
  };
  useEffect(() => {
    if (!followUp) return;
    if (changing) {
      if (!followUp.applying) setFollowUp({ ...followUp, applying: true });
      return;
    }
    const arrived = String(model?.currentValue ?? "") !== followUp.from;
    // Not begun yet: a conversation opened from its record starts first.
    if (!arrived && !followUp.applying) return;
    setFollowUp(undefined);
    const added = rows.filter((id) => !followUp.before.includes(id));
    if (!arrived || added.length === 0) { done(); return; }
    // Codex's Ultra and Claude Code's Ultracode are in the effort's panel.
    const first = added[0] === "ultra" ? "reasoning_effort" : added[0];
    menuRef.current?.querySelector<HTMLElement>(`[data-option="${first}"]`)?.focus();
    // `rows` is `rowKey`'s; `done` closes over nothing that changes here.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [followUp, changing, model?.currentValue, rowKey]);
  // A change that never began (its conversation could not start) leaves the menu as any choice does.
  useEffect(() => {
    if (!followUp || followUp.applying) return;
    const timer = window.setTimeout(() => { setFollowUp(undefined); done(); }, FOLLOW_UP_WAIT_MS);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [followUp]);
  // The Orchestrator's four rows are set together: a choice in one closes its
  // panel, not the menu, and the focus goes back to that row for the next.
  const chooseKeepingMenu = (option: SessionConfigOption, value: string) => {
    onApply(option, value);
    setPanel(undefined);
    menuRef.current?.querySelector<HTMLElement>(`[data-option="${option.id}"]`)?.focus();
  };
  const intoPanel = (event: ReactKeyboardEvent, id: string) => {
    const inward = panelOnLeft ? "ArrowLeft" : "ArrowRight";
    if (event.key !== inward && event.key !== "Enter" && event.key !== " ") return false;
    event.preventDefault();
    setPanel(id);
    setEnterPanel(true);
    return true;
  };
  const panelRow = (id: string, name: string, value: string | undefined, extra?: ReactNode) => {
    const expanded = panel === id;
    return <button key={id} aria-controls={expanded ? `${id}-panel` : undefined} aria-expanded={expanded} aria-haspopup="listbox" className={`model-menu-row has-panel${expanded ? " expanded" : ""}`} data-menu-row="" data-option={id}
      onClick={() => { window.clearTimeout(grace.current); setPanel(expanded ? undefined : id); }}
      onFocus={() => point(id, false)} onKeyDown={(event) => { intoPanel(event, id); }} onMouseEnter={() => point(id, true)} type="button">
      <span className="model-menu-copy"><strong>{name}</strong></span>
      {value !== undefined && <span className="model-menu-value">{value}{extra}</span>}
      <span aria-hidden="true" className="model-menu-chevron"><Icon name="chevron" size={12} /></span>
    </button>;
  };
  const leavePanel = (byPointer: boolean) => point(undefined, byPointer);
  const effortValueName = effortStanding === "" ? copy.defaultEffort : effort?.choices.find((choice) => choice.value === effortStanding)?.name ?? effortStanding;
  const defaultEffort = effort?.choices.find((choice) => choice.value === "" || choice.value === "default");
  const newSession = (option: SessionConfigOption | undefined) => option?.changeBehavior === "new_session" ? <small className="model-menu-hint">{copy.newSessionOnly}</small> : null;
  // The Orchestrator's two sides never run the same model at the same effort.
  const taken = panelOption ? orchestratorTaken(own)[panelOption.id] : undefined;
  const whyNot = (value: string) => {
    const by = value === panelOption?.currentValue ? undefined : taken?.[value];
    return by && words.orchestratorTaken[by.what][by.side];
  };
  return <div className="composer-config-picker" ref={container}>
    <button aria-expanded={open} className="composer-config-trigger" disabled={Boolean(changing)} onClick={() => (open ? close() : setOpen(true))} title={label} type="button">
      {trigger}<span aria-hidden="true" className="composer-config-chevron"><Icon name="chevron" size={12} /></span>
    </button>
    {open && <div aria-label={label} className="composer-config-popover model-menu" ref={menuRef} role="group" style={menuStyle}
      onKeyDown={(event) => {
        if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        moveAmongRows(event.currentTarget, event.key);
      }}>
      {model && (model.choices.length > 0
        ? <div aria-label={text.workbench.model} className="model-menu-models" role="listbox">
          {/* One line each, what a model is in its tooltip. */}
          {model.choices.map((choice) => <ChoiceRow choice={{ ...choice, name: choice.value === "" ? copy.defaultModel : versionedModelName(choice.name, choice.description) }} chosen={choice.value === model.currentValue} disabled={locked} key={choice.value}
            oneLine onChoose={() => chooseModel(model, choice.value)} onPoint={leavePanel} />)}
        </div>
        : <label className="composer-exact-value" onMouseEnter={() => leavePanel(true)}><span>{text.workbench.model}</span><input data-menu-row="" defaultValue={String(model.currentValue)} disabled={locked} key={String(model.currentValue)} onFocus={() => leavePanel(false)} placeholder={copy.exactValue}
          onBlur={(event) => onApply(model, event.target.value)}
          onKeyDown={(event) => { if (event.key === "Enter") choose(model, event.currentTarget.value); }}
        /></label>)}
      {newSession(model)}
      {effort && levels.length > 0 && <>
        <hr className="model-menu-separator" />
        {panelRow("reasoning_effort", text.workbench.reasoningEffort, effortValueName, maxed ? <Icon name="flame" size={12} /> : undefined)}
      </>}
      {own.length > 0 && <>
        <hr className="model-menu-separator" />
        {own.map((option) => option.id === "fast_mode" && !speedTiers(option)
          ? <SwitchRow about={option.description ?? undefined} disabled={locked} id={option.id} key={option.id} name={option.name} on={option.currentValue === "on"} onPoint={leavePanel} onToggle={() => onApply(option, option.currentValue === "on" ? "off" : "on")} />
          : panelRow(option.id, option.name, option.choices.find((choice) => choice.value === option.currentValue)?.name ?? (String(option.currentValue) || undefined)))}
      </>}
      {/* What explains the tiers is with them; with none to show, here. */}
      {notice && !(effort && levels.length > 0) && <p className="composer-config-notice" role="note">{notice}</p>}
      {onRefresh && <>
        <hr className="model-menu-separator" />
        <button className="model-menu-refresh" data-menu-row="" disabled={disabled || refreshing} onClick={onRefresh} onFocus={() => leavePanel(false)} onMouseEnter={() => leavePanel(true)} type="button">{refreshing ? text.workspaceHome.refreshingModels : text.workspaceHome.refreshModels}</button>
      </>}
    </div>}
    {panelShown && panelOption && <div aria-label={panelOption === effort ? text.workbench.reasoningEffort : panelOption.name} className="composer-config-popover model-menu-panel" id={`${panelOption.id}-panel`} ref={panelRef}
      style={panelStyle as CSSProperties} onMouseEnter={() => window.clearTimeout(grace.current)}
      onKeyDown={(event) => {
        if (event.key === (panelOnLeft ? "ArrowRight" : "ArrowLeft")) {
          event.preventDefault();
          menuRef.current?.querySelector<HTMLElement>(`[aria-controls="${panelOption.id}-panel"]`)?.focus();
          return;
        }
        if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        moveAmongRows(event.currentTarget, event.key);
      }}>
      {panelOption === effort ? <>
        <p className="model-menu-panel-about">{words.about}</p>
        <div aria-label={text.workbench.reasoningEffort} role="listbox">
          {defaultEffort && <ChoiceRow choice={{ ...defaultEffort, description: undefined }} chosen={effortStanding === defaultEffort.value} disabled={locked} onChoose={() => choose(effort, defaultEffort.value)} />}
          {levels.map((level, index) => <ChoiceRow badge={index === levels.length - 1 && levels.length > 1 ? <span className="model-menu-badge"><Icon name="flame" size={11} />{words.moreUsage}</span> : undefined}
            choice={{ ...level, description: undefined }} chosen={level.value === effortStanding} disabled={locked} key={level.value}
            // A tier of Codex's chosen while its Ultra is on turns the Ultra off; the tier it runs at leaves it on.
            onChoose={() => { if (!(ultra?.on && level.value === effortStanding && effort.currentValue !== level.value)) choose(effort, level.value); else done(); }} />)}
        </div>
        {ultra && <><hr className="model-menu-separator" /><SwitchRow about={ultra.about} disabled={locked} name={ultra.name} on={ultra.on} onToggle={ultra.toggle} tone="ultra" /></>}
        {notice && <p className="composer-config-notice" role="note">{notice}</p>}
        {newSession(effort)}
      </> : <>
        {/* What the choice is about: the window in Synchord's words, the style in Claude Code's. */}
        {(panelOption.id === "context_window" || panelOption.description) && <p className="model-menu-panel-about">{panelOption.id === "context_window" ? text.workbench.contextWindowHint : panelOption.description}</p>}
        <div aria-label={panelOption.name} role="listbox">
          {/* Models one line each, as the menu's own; what each is in its tooltip. */}
          {panelOption.choices.map((choice) => <ChoiceRow choice={choice} chosen={choice.value === panelOption.currentValue} disabled={locked} key={choice.value}
            oneLine={panelOption.id.endsWith("_model") || panelOption.id === "advisor"} why={whyNot(choice.value)}
            onChoose={() => (ORCHESTRATOR_IDS as readonly string[]).includes(panelOption.id) ? chooseKeepingMenu(panelOption, choice.value) : choose(panelOption, choice.value)} />)}
        </div>
        {newSession(panelOption)}
      </>}
    </div>}
  </div>;
}

export function modeTone(value: SessionConfigValue): "neutral" | "warning" | "danger" {
  const normalized = String(value).toLocaleLowerCase();
  // Substrings rather than exact values, so a vendor's spelling variant is
  // still caught. `dangerousConfig.test.ts` holds this list to the one the
  // safety layer actually acts on -- they agreed only by accident until then.
  if (["bypass", "yolo", "full-access", "full_access", "approve", "allowall"].some((part) => normalized.includes(part))) return "danger";
  if (["accept", "edit", "auto", "agent"].some((part) => normalized.includes(part))) return "warning";
  return "neutral";
}

export function ComposerModePicker({ changing, disabled, footer, held, label, menuLabel, notes, onChange, onNewSession, options, openRequest }: {
  changing?: string;
  disabled: boolean;
  /** A choice the service would refuse, by control and value, and why: greyed, the reason in its row. */
  held?: Readonly<Record<string, Readonly<Record<string, string>>>>;
  /** What the closed control says, in place of its first mode (Claude Code's agent and style). */
  label?: string;
  /** The open menu's own name, where it is not the Agent's modes. */
  menuLabel?: string;
  /** Said under the choices: what is still being read, or could not be. */
  footer?: ReactNode;
  /** A section's own note in place of when its choice applies (the start page's start-only agent). */
  notes?: Readonly<Record<string, string>>;
  /** Changes when a mode command without a value asks for this menu. */
  openRequest?: number;
  onChange: (configId: string, value: SessionConfigValue) => void;
  onNewSession: (configId?: string, value?: SessionConfigValue) => void;
  options: SessionConfigOption[];
}) {
  const uiText = useUiText();
  const copy = uiText.daily;
  const [open, setOpen] = useState(false);
  const container = useRef<HTMLDivElement>(null);
  const popoverStyle = useComposerPopoverPosition(container, open);
  useDismissablePopover(container, open, useCallback(() => setOpen(false), []));
  useEffect(() => { if (openRequest && !disabled) setOpen(true); }, [openRequest, disabled]);
  const locale = useLocale();
  const visible = composerModeOptions(localizedOptions(locale, options));
  // Read from the adapter's own words, before they are put in the reader's.
  const sandboxNote = sandboxUnavailableNote(locale, options.find((option) => option.id === "permission_mode")?.description);
  if (visible.length === 0 && !footer) return null;
  const summary = composerModeSummary(visible);
  const tone = visible.reduce<"neutral" | "warning" | "danger">((current, option) => {
    const next = modeTone(option.currentValue);
    if (current === "danger" || next === "danger") return "danger";
    if (current === "warning" || next === "warning") return "warning";
    return "neutral";
  }, "neutral");
  const changingOption = visible.find((option) => option.id === changing);
  return (
    <div className="composer-mode-picker" ref={container}>
      <button
        aria-expanded={open}
        className={`composer-mode-trigger ${tone}`}
        disabled={Boolean(changing)}
        onClick={() => setOpen((current) => !current)}
        title={summary.title}
        type="button"
      >
        {/* Only when there is something to warn about. Rendered on every mode
            it marked nothing, and a warning that is always present is not a
            warning — which weakens exactly the Bypass signal an earlier decision requires.
            The mark carries the warning in its colour and the label stays
            quiet: the user runs in full access by choice, and a
            label in red all day read as an alarm rather than a state. */}
        {tone !== "neutral" && <span aria-hidden="true" className="composer-mode-indicator"><Icon name="shieldOff" size={14} /></span>}
        <span>{changingOption ? copy.applying : label ?? summary.label}</span>
        {!changingOption && !label && summary.extra && <span className="composer-mode-count">{summary.extra}</span>}
        <span aria-hidden="true" className="composer-config-chevron"><Icon name="chevron" size={12} /></span>
      </button>
      {open && (
        <div aria-label={menuLabel ?? copy.agentModes} className="composer-mode-popover" role="group" style={popoverStyle}>
          {visible.map((option) => {
            const requiresNewSession = option.changeBehavior === "new_session";
            return <div className="composer-mode-section" key={option.id}>
              {/* The approval dimension every Agent has reads the same in the
                  window's language, whatever the Agent calls it (Codex
                  "Permissions", Muse "Approval mode"); any other dimension,
                  such as Codex's and Grok's Default or Plan, keeps its own name. */}
              <div className="composer-config-heading"><strong>{option.id === "permission_mode" ? uiText.workbench.permissionMode : option.name}</strong><small>{notes?.[option.id] ?? (requiresNewSession ? copy.newSessionOnly : copy.nextSend)}</small></div>
              {/* Muse's profile governs and its approval mode is one axis of it;
                  Grok's ask/auto leaves the launch sandbox as it was. Each says so. */}
              {SELF_NAMED_MODES.has(option.id) && option.description && <p className="composer-mode-note">{option.description}</p>}
              {/* Muse's shell waits for its own sandbox setup. */}
              {option.id === "permission_mode" && sandboxNote && <p className="composer-mode-note is-warning" role="note">{sandboxNote}</p>}
              {option.choices.map((choice) => {
                const selected = choice.value === option.currentValue;
                const why = selected ? undefined : held?.[option.id]?.[choice.value];
                return (
                  <button
                    aria-pressed={selected}
                    className={`composer-mode-choice ${modeTone(choice.value)} ${selected ? "selected" : ""}`}
                    disabled={disabled || Boolean(changing) || Boolean(why)}
                    key={choice.value}
                    onClick={() => {
                      // With another dimension to set (Codex's approval and its
                      // Default or Plan), the menu stays for it; a new
                      // conversation's choice goes to the start page.
                      if (requiresNewSession || visible.length < 2) setOpen(false);
                      if (requiresNewSession) onNewSession(option.id, choice.value);
                      else onChange(option.id, choice.value);
                    }}
                    type="button"
                  >
                    <span className="composer-mode-choice-mark" />
                    <span><strong>{choice.name}</strong>{why ? <small className="composer-mode-choice-held">{why}</small> : choice.description && <small>{choice.description}</small>}</span>
                    {selected && <span aria-hidden="true" className="composer-mode-check">✓</span>}
                  </button>
                );
              })}
            </div>;
          })}
          {footer && <div className="composer-mode-footer">{footer}</div>}
        </div>
      )}
    </div>
  );
}
