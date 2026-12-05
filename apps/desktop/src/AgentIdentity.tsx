import { INSTALLABLE, installedComponents } from "./AgentInstallationDetails";
import { useCallback, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";

import { AGENT_GLYPHS, type AgentGlyph } from "./agentGlyphs";
import { Icon } from "./Icon";
import type { StartSetting } from "./StartSettings";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { AgentKind } from "./generated/AgentKind";
import { presentationFor, type AgentPresentationPreference } from "./desktopSettings";
import { useUiText } from "./locale";
import { useBesidePopoverPosition, useComposerPopoverPosition } from "./useComposerPopoverPosition";
import { useDismissablePopover } from "./useDismissablePopover";

/**
 * The product's own name, for the places that have no descriptor to read.
 *
 * Reported from use: the avatar settings listed `codex` / `claude` / `grok`
 * while every other surface said Codex, Claude Code and Grok Build. The names
 * already existed here; that list was simply printing the wire id.
 */
export const AGENT_PRODUCT_NAMES: Record<AgentKind, string> = {
  grok: "Grok Build",
  muse: "Muse Code",
  codex: "Codex",
  claude: "Claude Code",
  antigravity: "Antigravity",
};

function AgentGlyph({ agent }: { agent: AgentKind }) {
  // A kind this build does not know (newer saved data) gets the generic mark.
  const glyph: AgentGlyph | undefined = AGENT_GLYPHS[agent];
  if (glyph) {
    return (
      <svg aria-hidden="true" viewBox={glyph.viewBox}>
        {glyph.paths.map((d) => <path d={d} fill="currentColor" key={d} />)}
      </svg>
    );
  }

  return (
    <svg aria-hidden="true" fill="none" viewBox="0 0 24 24">
      <g stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="1.65">
        <path d="M12 3.8 19.2 8v8L12 20.2 4.8 16V8Z" />
        <path d="m8.2 14.8 3.8-7 3.8 7M9.7 12.1h4.6" />
      </g>
    </svg>
  );
}

/**
 * The colour an avatar actually uses when no local accent is chosen.
 *
 * `accentColors.default` is `undefined` on purpose: it means "set no
 * `--agent-local-accent`", so the mark falls through to the per-Agent
 * `--agent-color` in the stylesheet. The Settings swatch previewed that case as
 * `var(--accent)` -- the theme accent, which is none of these -- so it showed a
 * colour the avatar beside it was not using. Reported from use.
 *
 * These mirror `.agent-avatar-mark.<agent>` in styles.css, and a guard asserts
 * they still agree: two lists of colours that only look the same is the defect
 * this exists to close, not a second one to introduce.
 */
export const agentDefaultColors: Record<AgentKind, string> = {
  // Black marks follow the ink so they stay visible on a dark theme.
  grok: "var(--text-primary)",
  codex: "var(--text-primary)",
  muse: "#5b4bff",
  claude: "#d97757",
  antigravity: "#4285f4",
};

export const accentColors = { default: undefined, blue: "#76a7ff", violet: "#b795f5", orange: "#f2a65a", rose: "#ff7f9b", cyan: "#74d7e8", green: "#7ee2b8", yellow: "#f2d06b", red: "#ff6b7d", teal: "#4fd1c5", lime: "#a6d96a", slate: "#9aa7b5" } as const;

export function AgentAvatar({ agent, className = "", size = 30, label, presentation, bitmapSrc }: {
  agent: AgentKind;
  className?: string;
  size?: number;
  label?: string;
  presentation?: AgentPresentationPreference;
  bitmapSrc?: string;
}) {
  const initials = (label ?? AGENT_PRODUCT_NAMES[agent]).split(/\s+/).map((part) => part[0]).join("").slice(0, 2).toLocaleUpperCase();
  const showBitmap = presentation?.avatarStyle === "bitmap" && Boolean(bitmapSrc);
  return (
    <span className={`agent-avatar-mark ${agent} ${className}`} data-agent={agent} style={{ fontSize: size, height: size, width: size, "--agent-local-accent": accentColors[presentation?.accent ?? "default"] } as CSSProperties}>
      {showBitmap ? <img alt="" className="agent-avatar-bitmap" src={bitmapSrc} /> : presentation?.avatarStyle === "initials" ? <b className="agent-avatar-initials">{initials}</b> : <AgentGlyph agent={agent} />}
    </span>
  );
}

/**
 * An Agent that cannot start yet and can still be chosen, because what it
 * lacks is installed from Synchord: Antigravity's desktop server, and a
 * missing Codex, Claude Code, Muse Code or Grok Build (`INSTALLABLE`). Choosing it leads to the
 * start page saying so, with the way to install it.
 */
export function installable(agent: AgentDescriptor): boolean {
  return !agent.available && installedComponents(agent).some((component) => !component.available && INSTALLABLE.has(`${agent.id}_${component.component}`));
}

/** How long another row is pointed at before it takes the panel away: the way to the panel can cross it. */
const BESIDE_GRACE_MS = 250;
const MENU_WIDTH = 272;
const BESIDE_WIDTH = 284;
const OPTIONS_WIDTH = 272;

/** Moves focus among a list's rows with the arrow keys, Home and End. */
function moveAmong(list: HTMLElement, selector: string, key: string) {
  const buttons = Array.from(list.querySelectorAll<HTMLButtonElement>(`${selector}:not(:disabled)`));
  const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
  const next = key === "Home" ? 0 : key === "End" ? buttons.length - 1 : (index + (key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length;
  buttons[next]?.focus();
}
const MOVES = ["ArrowDown", "ArrowUp", "Home", "End"];

/** Whether a block placed beside another went to its left. */
const onLeftOf = (block: CSSProperties | undefined, of: CSSProperties | undefined) =>
  typeof block?.left === "number" && typeof of?.left === "number" && block.left < of.left;

/**
 * The Agent menu: the Agents,
 * and beside the one pointed at, its start choices one row each, each row's
 * options in a third block beside it on a click. Every Agent's row that has
 * some opens them, not only the chosen Agent's, so they show without picking
 * it and opening the menu again; a choice made
 * beside another Agent picks that Agent. A choice closes the third block and
 * leaves the menu open on its row for the next (several groups: a choice in
 * one does not close the menu); one that opens a dialog closes the menu. The
 * button says only the Agent: what was changed is under the box
 * (`StartSettingTags`).
 */
export function AgentPicker({ agents, disabled, selected, sessionVersion, presentations = [], avatars = {}, onSelect, footer, settingsOf, onOpenChange }: {
  agents: AgentDescriptor[];
  disabled: boolean;
  selected: AgentKind;
  sessionVersion?: string;
  presentations?: AgentPresentationPreference[];
  avatars?: Partial<Record<AgentKind, string>>;
  onSelect: (agent: AgentDescriptor) => void;
  footer?: ReactNode;
  /** An Agent's start choices; none, and its row has no panel beside it. */
  settingsOf?: (agent: AgentKind) => readonly StartSetting[] | undefined;
  /** The menu opened or closed: what is beside the other Agents is read while it is open. */
  onOpenChange?: (open: boolean) => void;
}) {
  const text = useUiText();
  const [open, setOpen] = useState(false);
  const [pointed, setPointed] = useState<AgentKind>();
  // The row of the panel whose options are open beside it.
  const [expanded, setExpanded] = useState<string>();
  // Where the focus goes once the blocks it goes into are drawn.
  const [focusTo, setFocusTo] = useState<"beside" | "options" | { row: string }>();
  const grace = useRef<number | undefined>(undefined);
  const root = useRef<HTMLDivElement>(null);
  const besideRef = useRef<HTMLDivElement>(null);
  const optionsRef = useRef<HTMLDivElement>(null);
  const selectedDescriptor = agents.find((agent) => agent.id === selected);
  const name = selectedDescriptor?.name ?? AGENT_PRODUCT_NAMES[selected];
  const version = sessionVersion ?? selectedDescriptor?.version ?? "Agent unavailable";
  const settingsFor = (agent: AgentKind | undefined) => {
    const settings = agent === undefined ? undefined : settingsOf?.(agent);
    return settings && settings.length > 0 ? settings : undefined;
  };

  const popoverStyle = useComposerPopoverPosition(root, open, MENU_WIDTH);
  const settings = open ? settingsFor(pointed) : undefined;
  const besideStyle = useBesidePopoverPosition(root, popoverStyle, settings !== undefined, BESIDE_WIDTH);
  const besideOnLeft = onLeftOf(besideStyle, popoverStyle);
  const shown = settings?.find((setting) => setting.id === expanded);
  // On the side the panel went, where there is room: not back over the menu.
  const optionsStyle = useBesidePopoverPosition(root, besideStyle, shown !== undefined, OPTIONS_WIDTH, besideOnLeft ? "left" : "right");
  const optionsOnLeft = onLeftOf(optionsStyle, besideStyle);
  const pointedName = agents.find((agent) => agent.id === pointed)?.name ?? (pointed && AGENT_PRODUCT_NAMES[pointed]);
  const close = useCallback(() => { window.clearTimeout(grace.current); setOpen(false); setPointed(undefined); setExpanded(undefined); }, []);
  // Opened on the selected Agent's row, its panel with it: not left to the
  // focus that row is given, which a window in the background never reports.
  const openMenu = () => { setPointed(selected); setOpen(true); };
  const done = () => { close(); root.current?.querySelector<HTMLButtonElement>(".agent-picker-trigger")?.focus(); };
  const rowOf = (agent: AgentKind | undefined) => agent === undefined ? null
    : root.current?.querySelector<HTMLButtonElement>(`.agent-picker-menu [role="option"][data-agent="${agent}"]`);
  // The options' block closes, and the focus is back on its row.
  const closeOptions = () => { if (expanded !== undefined) setFocusTo({ row: expanded }); setExpanded(undefined); };
  const expandedRef = useRef(expanded);
  expandedRef.current = expanded;
  const closeOptionsRef = useRef(closeOptions);
  closeOptionsRef.current = closeOptions;
  // Escape closes the options' block first, then the menu with its panel.
  useDismissablePopover(root, open, close, undefined, () => {
    if (expandedRef.current === undefined) return false;
    closeOptionsRef.current();
    return true;
  });
  useEffect(() => { onOpenChange?.(open); }, [open, onOpenChange]);
  useEffect(() => () => window.clearTimeout(grace.current), []);
  // Another Agent's panel closes what was open beside the last one's.
  useEffect(() => { setExpanded(undefined); }, [pointed]);
  useEffect(() => {
    if (open) (root.current?.querySelector<HTMLButtonElement>('.agent-picker-menu [role="option"][aria-selected="true"]:not(:disabled)')
      ?? root.current?.querySelector<HTMLButtonElement>('.agent-picker-menu [role="option"]:not(:disabled)'))?.focus();
  }, [open]);
  useEffect(() => {
    if (focusTo === undefined) return;
    if (focusTo === "beside") {
      if (!settings) return;
      besideRef.current?.querySelector<HTMLElement>("[data-setting]")?.focus();
    } else if (focusTo === "options") {
      if (!shown) return;
      const block = optionsRef.current;
      (block?.querySelector<HTMLElement>('[role="option"][aria-selected="true"]:not(:disabled)') ?? block?.querySelector<HTMLElement>('[role="option"]:not(:disabled), button'))?.focus();
    } else besideRef.current?.querySelector<HTMLElement>(`[data-setting="${focusTo.row}"]`)?.focus();
    setFocusTo(undefined);
  }, [focusTo, settings, shown]);
  // Another row pointed at takes a panel away after a moment, not at once:
  // the way from a row to its panel can cross the rows below it.
  const point = (agent: AgentKind, byPointer: boolean) => {
    window.clearTimeout(grace.current);
    if (!byPointer || agent === pointed || pointed === undefined || !settingsFor(pointed)) setPointed(agent);
    else grace.current = window.setTimeout(() => setPointed(agent), BESIDE_GRACE_MS);
  };
  // The keys that lead into a block beside and back, by the side it went.
  const into = (left: boolean) => left ? "ArrowLeft" : "ArrowRight";
  const outOf = (left: boolean) => left ? "ArrowRight" : "ArrowLeft";
  const ordered = [...agents.filter((agent) => agent.available), ...agents.filter((agent) => !agent.available)];
  return (
    <div className="agent-picker" ref={root}>
      <button
        aria-expanded={open}
        aria-haspopup="listbox"
        className="agent-picker-trigger"
        disabled={disabled}
        onClick={() => (open ? close() : openMenu())}
        title={[name, version, selectedDescriptor?.path].filter(Boolean).join("\n")}
        type="button"
      >
        <AgentAvatar agent={selected} bitmapSrc={avatars[selected]} label={name} presentation={presentationFor(presentations, selected)} size={18} />
        <span className="agent-picker-copy"><strong>{name}</strong></span>
        <span aria-hidden="true" className="composer-config-chevron"><Icon name="chevron" size={11} /></span>
      </button>
      {open && (
        <div className="agent-picker-menu" style={popoverStyle}>
          <div aria-label={text.workbench.agent} role="listbox" onKeyDown={(event) => {
            const row = (document.activeElement as HTMLElement | null)?.closest<HTMLElement>('[role="option"]');
            const rowAgent = row?.dataset.agent as AgentKind | undefined;
            if (event.key === into(besideOnLeft) && rowAgent && settingsFor(rowAgent)) {
              event.preventDefault();
              window.clearTimeout(grace.current);
              setPointed(rowAgent);
              setFocusTo("beside");
              return;
            }
            if (!MOVES.includes(event.key)) return;
            event.preventDefault();
            moveAmong(event.currentTarget, '[role="option"]', event.key);
          }}>
          {ordered.map((agent) => {
            const active = agent.id === selected;
            const more = agent.available && settingsFor(agent.id) !== undefined;
            return <button aria-selected={active} className={`agent-picker-option ${active ? "selected" : ""}`} data-agent={agent.id} disabled={!agent.available && !installable(agent)} key={agent.id}
              onClick={() => { onSelect(agent); done(); }} onFocus={() => point(agent.id, false)} onMouseEnter={() => point(agent.id, true)}
              role="option" title={[agent.version, agent.path].filter(Boolean).join("\n")} type="button">
              <AgentAvatar agent={agent.id} bitmapSrc={avatars[agent.id]} label={agent.name} presentation={presentationFor(presentations, agent.id)} size={22} />
              <span><strong>{agent.name}</strong></span>
              {agent.available ? <span aria-hidden="true" className="agent-picker-check">{active ? "✓" : ""}</span> : <small>{installable(agent) ? text.agentUpdate.notInstalled : text.account.unavailable}</small>}
              {/* More beside it: the Agent's own start choices. */}
              {more && <span aria-hidden="true" className="agent-picker-beside-hint"><Icon name="chevron" size={11} /></span>}
            </button>;
          })}
          </div>
          {footer && <div className="agent-picker-details">{footer}</div>}
        </div>
      )}
      {settings && (
        <div aria-label={text.workbench.startSettingsOf(pointedName ?? "")} className="agent-picker-beside" ref={besideRef} role="group" style={besideStyle}
          onMouseEnter={() => window.clearTimeout(grace.current)}
          onKeyDown={(event) => {
            const row = (event.target as HTMLElement).closest<HTMLElement>("[data-setting]");
            if (event.key === outOf(besideOnLeft)) { event.preventDefault(); setExpanded(undefined); rowOf(pointed)?.focus(); return; }
            if (row && (event.key === into(besideOnLeft) || event.key === "Enter" || event.key === " ")) {
              event.preventDefault();
              setExpanded(row.dataset.setting);
              setFocusTo("options");
              return;
            }
            if (!MOVES.includes(event.key)) return;
            event.preventDefault();
            moveAmong(event.currentTarget, "[data-setting]", event.key);
          }}>
          <p className="agent-picker-beside-heading"><span>{text.workbench.startSettingsOf(pointedName ?? "")}</span><small>{text.workbench.startOnly}</small></p>
          {settings.map((setting) => {
            const isOpen = setting.id === expanded;
            return <button aria-controls={isOpen ? "agent-picker-options" : undefined} aria-expanded={isOpen} aria-haspopup="listbox" className={`model-menu-row has-panel start-settings-row${isOpen ? " expanded" : ""}`}
              data-setting={setting.id} key={setting.id} onClick={() => { window.clearTimeout(grace.current); setExpanded(isOpen ? undefined : setting.id); }}
              title={text.workbench.startSettingAbout(setting.name, setting.value)} type="button">
              <span className="model-menu-copy"><strong>{setting.name}</strong></span>
              <span className={`model-menu-value${setting.tag ? " changed" : ""}`}>{setting.value}</span>
              <span aria-hidden="true" className="model-menu-chevron"><Icon name="chevron" size={12} /></span>
            </button>;
          })}
        </div>
      )}
      {shown && (
        <div aria-label={shown.name} className="agent-picker-beside agent-picker-options" id="agent-picker-options" ref={optionsRef} role="group" style={optionsStyle}
          onMouseEnter={() => window.clearTimeout(grace.current)}
          onKeyDown={(event) => {
            if (event.key === outOf(optionsOnLeft)) { event.preventDefault(); closeOptions(); return; }
            const list = (event.target as HTMLElement).closest<HTMLElement>('[role="listbox"]');
            if (!list || !MOVES.includes(event.key)) return;
            event.preventDefault();
            moveAmong(list, '[role="option"]', event.key);
          }}>
          {shown.render(done, closeOptions)}
        </div>
      )}
    </div>
  );
}
