import { useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";

import type { WebAppId } from "./desktopHostContract";
import { Icon, type IconName } from "./Icon";

/**
 * What a panel tab shows: one of the workbench's views, a new tab's page of
 * choices, or a vendor's web app.
 */
export type DockView = "files" | "changes" | "activity" | "browser" | "background" | "review" | "collaboration" | "side" | "new" | "history" | "downloads" | "subagents" | "pulls" | `web:${WebAppId}`
  // A web page the user opened, by the host's id for it.
  | `page:${string}`
  // The conversation, as the first tab while the panel fills the workbench;
  // never an open tab of its own.
  | "conversation";

/** A tab's element id; a web app's view has a colon, which a selector cannot take. */
export function dockTabId(view: DockView): string {
  return `inspector-tab-${view.replace(":", "-")}`;
}

/** A view of the tools panel, as its tab shows it. */
export interface DockTab {
  view: DockView;
  label: string;
  icon: IconName;
  /** What the view holds, when that is known and not zero. */
  count?: number;
  /** Said with the count when something in the view waits for the user. */
  attention?: string;
  /** Follows the header's Panel while the panel is closed even with no count:
   *  a view there is no other way back to. */
  keep?: boolean;
  /** Cannot be closed: the conversation's tab in the full view. */
  fixed?: boolean;
}

/** A tab's name for a screen reader: its label, then what it holds. */
function tabName(tab: DockTab): string {
  return [tab.label, tab.count, tab.attention].filter((part) => part !== undefined && part !== "").join(", ");
}

/**
 * The tools panel's views as named tabs across its top.
 *
 * They were six icons in the header, and the user found that nobody new to
 * the app could tell what they opened. Named, with what each
 * holds, they are readable before they are clicked. When the panel is too
 * narrow for the names -- it can be dragged to 300px, and some languages'
 * names are long -- each falls back to its icon, still named for a screen
 * reader and in its tooltip; a hidden copy of the strip is what measures
 * whether the names fit.
 *
 * They open and close like a browser's: ＋ opens a new tab, whose
 * page offers the tools and the web apps, × or Delete closes one.
 */
export function DockTabs({ tabs, active, label, onSelect, onClose, onNew, closeLabel, newLabel }: {
  tabs: readonly DockTab[];
  active: DockView | undefined;
  label: string;
  onSelect: (view: DockView) => void;
  onClose?: (view: DockView) => void;
  onNew?: () => void;
  closeLabel?: (name: string) => string;
  newLabel?: string;
}) {
  const frame = useRef<HTMLDivElement>(null);
  const measure = useRef<HTMLDivElement>(null);
  const plus = useRef<HTMLButtonElement>(null);
  const [compact, setCompact] = useState(false);
  const fit = useRef<() => void>(undefined);
  useLayoutEffect(() => {
    const outer = frame.current;
    const natural = measure.current;
    if (!outer || !natural || typeof ResizeObserver === "undefined") return;
    fit.current = () => setCompact(natural.scrollWidth > outer.clientWidth - (plus.current ? plus.current.offsetWidth + 4 : 0));
    const observer = new ResizeObserver(() => fit.current?.());
    observer.observe(outer);
    return () => {
      observer.disconnect();
      fit.current = undefined;
    };
  }, []);
  // Names and counts change without the panel changing width.
  useLayoutEffect(() => fit.current?.());

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const at = tabs.findIndex((tab) => tab.view === active);
    if (event.key === "Delete" && onClose && at >= 0 && !tabs[at].fixed) {
      event.preventDefault();
      onClose(tabs[at].view);
      return;
    }
    const next = event.key === "ArrowRight" ? at + 1 : event.key === "ArrowLeft" ? at - 1
      : event.key === "Home" ? 0 : event.key === "End" ? tabs.length - 1 : undefined;
    if (next === undefined || tabs.length === 0) return;
    event.preventDefault();
    const tab = tabs[(next + tabs.length) % tabs.length];
    onSelect(tab.view);
    event.currentTarget.querySelector<HTMLElement>(`#${dockTabId(tab.view)}`)?.focus();
  }

  return (
    <div className="dock-tabs-frame" ref={frame}>
      <div aria-label={label} className={`dock-tabs${compact ? " compact" : ""}`} onKeyDown={onKeyDown} role="tablist">
        {tabs.map((tab) => {
          const selected = tab.view === active;
          return (
            <span className={`dock-tab-item${selected ? " active" : ""}`} key={tab.view} role="presentation">
              <button aria-controls="inspector-panel" aria-label={tabName(tab)} aria-selected={selected} className="dock-tab" id={dockTabId(tab.view)}
                onClick={() => onSelect(tab.view)} role="tab" tabIndex={selected || (active === undefined && tab === tabs[0]) ? 0 : -1} title={tab.label} type="button">
                {compact && <Icon name={tab.icon} size={15} />}
                {!compact && <span className="dock-tab-label">{tab.label}</span>}
                {tab.count !== undefined && <span className="dock-tab-count">{tab.count}</span>}
                {tab.attention && <span aria-hidden="true" className="dock-tab-attention" />}
              </button>
              {onClose && !tab.fixed && <button aria-label={closeLabel ? closeLabel(tab.label) : `Close ${tab.label}`} className="dock-tab-close" onClick={() => onClose(tab.view)} tabIndex={-1} title={closeLabel ? closeLabel(tab.label) : undefined} type="button"><Icon name="close" size={12} /></button>}
            </span>
          );
        })}
      </div>
      {onNew && <button aria-label={newLabel ?? "New tab"} className="dock-tab-new" onClick={onNew} ref={plus} title={newLabel} type="button"><Icon name="plus" size={14} /></button>}
      <div aria-hidden="true" className="dock-tabs dock-tabs-measure" ref={measure}>
        {tabs.map((tab) => (
          <span className="dock-tab-item" key={tab.view}>
            <span className="dock-tab">
              <span className="dock-tab-label">{tab.label}</span>
              {tab.count !== undefined && <span className="dock-tab-count">{tab.count}</span>}
              {tab.attention && <span className="dock-tab-attention" />}
            </span>
            {onClose && !tab.fixed && <span className="dock-tab-close" />}
          </span>
        ))}
      </div>
    </div>
  );
}

/**
 * The header's one control for the tools panel, named. While the panel is
 * closed the views with something in them follow it, each opening its view,
 * so closing the panel does not hide that three files changed or that a
 * command still runs.
 */
export function ToolsToggle({ open, label, showLabel, hideLabel, tabs, onToggle, onOpen }: {
  open: boolean;
  label: string;
  showLabel: string;
  hideLabel: string;
  tabs: readonly DockTab[];
  onToggle: () => void;
  onOpen: (view: DockView) => void;
}) {
  const waiting = open ? [] : tabs.filter((tab) => tab.count !== undefined || tab.attention || tab.keep);
  return (
    <div className="header-tools">
      <button aria-label={open ? hideLabel : showLabel} className={`header-tools-button${open ? " active" : ""}`} onClick={onToggle} title={open ? hideLabel : showLabel} type="button">
        <Icon name="panelRight" size={15} /><span>{label}</span>
      </button>
      {waiting.map((tab) => (
        <button aria-label={tabName(tab)} className={`header-tools-count${tab.attention ? " attention" : ""}`} key={tab.view} onClick={() => onOpen(tab.view)} title={tab.label} type="button">
          <span>{tab.label}</span>
          {tab.count !== undefined && <strong>{tab.count}</strong>}
          {tab.attention && <span aria-hidden="true" className="dock-tab-attention" />}
        </button>
      ))}
    </div>
  );
}
