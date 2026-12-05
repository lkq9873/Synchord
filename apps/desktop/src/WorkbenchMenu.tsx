import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";

import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { useDismissablePopover } from "./useDismissablePopover";
import { UserAvatar } from "./UserAvatar";
import type { UserProfile } from "./userProfile";

/** Local application controls, under the user's own picture and name. Neither
 * implies a vendor account.
 *
 * Two groups: pages that show something (allowance, tokens, updates, tools,
 * history) above the line, the application itself (its settings, its light
 * or dark) below it. The picture and name at the top open the profile; that
 * was a row of the lower group until 2026-10-14.
 *
 * The corner is the person alone, picture and name, as
 * Claude's desktop has it; while a service does not answer the picture
 * carries a dot and the line above says which. */
export function WorkbenchMenu({ attention = false, connected, profile, name, onEditProfile, onAgentUpdates, onUsage, onUsageStats, onScheduled, onToolsExtensions, onSettings, onHistory, onToggleTheme, dark, settingsShortcut }: {
  /** A service is not answering; the line above the corner says which. */
  attention?: boolean;
  connected: boolean;
  profile: UserProfile;
  /** The name shown: the profile's, else the computer account's. */
  name: string;
  onEditProfile: () => void;
  onAgentUpdates: () => void;
  onUsage: () => void;
  onUsageStats?: () => void;
  /** Scheduled tasks. */
  onScheduled?: () => void;
  onToolsExtensions: () => void;
  onSettings: () => void;
  onHistory?: () => void;
  onToggleTheme: () => void;
  dark: boolean;
  settingsShortcut: string;
}) {
  const text = useUiText();
  const root = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const id = useId();
  useDismissablePopover(root, open, () => setOpen(false));
  useEffect(() => {
    if (open) root.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus();
  }, [open]);
  function select(action: () => void) {
    setOpen(false);
    root.current?.querySelector<HTMLButtonElement>("button[aria-expanded]")?.focus();
    action();
  }
  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'));
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === "ArrowDown" ? (index + 1) % items.length : event.key === "ArrowUp" ? (index - 1 + items.length) % items.length : event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : undefined;
    if (next !== undefined) { event.preventDefault(); event.stopPropagation(); items[next]?.focus(); }
  }
  return <div className="workbench-menu" ref={root}>
    <button className="workbench-menu-trigger" aria-label={text.appMenu.title} title={text.appMenu.title} aria-expanded={open} aria-controls={open ? id : undefined} aria-haspopup="menu" type="button"
      onClick={() => setOpen(!open)}
      onKeyDown={(event) => { if (event.key === "ArrowUp" || event.key === "ArrowDown") { event.preventDefault(); setOpen(true); } }}>
      <UserAvatar name={name} profile={profile} />
      <span className="workbench-menu-name">{name || "Synchord"}</span>
      {attention && <i aria-hidden="true" className="workbench-menu-attention" />}
    </button>
    {open && <div className="workbench-menu-popover" role="menu" aria-label={text.appMenu.title} id={id} onKeyDown={navigate}>
      <button className="workbench-menu-heading" onClick={() => select(onEditProfile)} role="menuitem" title={text.profile.edit} type="button"><UserAvatar name={name} profile={profile} /><span><strong>{name || "Synchord"}</strong><small>{text.profile.edit}</small></span></button>
      <button type="button" role="menuitem" onClick={() => select(onUsage)}><Icon name="gauge" size={17} /><span>{text.agentStatus.usage.title}</span></button>
      {onUsageStats && <button type="button" role="menuitem" onClick={() => select(onUsageStats)}><Icon name="chart" size={17} /><span>{text.usageStats.menuTitle}</span></button>}
      {onScheduled && <button type="button" role="menuitem" disabled={!connected} onClick={() => select(onScheduled)}><Icon name="schedule" size={17} /><span>{text.scheduled.title}</span></button>}
      <button type="button" role="menuitem" onClick={() => select(onAgentUpdates)}><Icon name="update" size={17} /><span>{text.agentStatus.updates.title}</span></button>
      <button type="button" role="menuitem" onClick={() => select(onToolsExtensions)}><Icon name="puzzle" size={17} /><span>{text.toolsExtensions.title}</span></button>
      {onHistory && <button type="button" role="menuitem" disabled={!connected} onClick={() => select(onHistory)}><Icon name="history" size={17} /><span>{text.history.title}</span></button>}
      <div className="workbench-menu-divider" role="separator" />
      <button type="button" role="menuitem" onClick={() => select(onSettings)}><Icon name="settings" size={17} /><span>{text.workbench.settings}</span><kbd>{settingsShortcut}</kbd></button>
      <button type="button" role="menuitem" onClick={() => select(onToggleTheme)}><Icon name={dark ? "sun" : "moon"} size={17} /><span>{dark ? text.appMenu.light : text.appMenu.dark}</span></button>
    </div>}
  </div>;
}
