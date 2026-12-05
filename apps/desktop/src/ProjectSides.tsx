import { useRef, useState } from "react";

import type { AgentEnvironment } from "./desktopHostContract";
import { Icon } from "./Icon";
import { useUiText } from "./locale";
import { useDismissablePopover } from "./useDismissablePopover";

/**
 * Where a project's folders are and its conversations run, as Codex desktop
 * offers it since 2026-11-20: This computer is
 * Windows, WSL its distribution. With one service there is one side.
 */
export interface ProjectSide {
  environment: AgentEnvironment;
  name: string;
  /** Said beside the name in a menu: Windows, for This computer. */
  detail?: string;
  /**
   * Its service, where it is not connected: still listed, greyed, with the way
   * to connect it. A side with no service at all, as
   * without WSL, is not listed.
   */
  state?: "disconnected" | "connecting" | "failed";
}

/** A Windows path into a WSL distribution: `\\wsl.localhost\Ubuntu\…` or `\\wsl$\Ubuntu\…`. */
const WSL_UNC = /^\\\\(?:\?\\UNC\\)?(?:wsl\.localhost|wsl\$)\\([^\\]+)(\\.*)?$/i;

/** The folder is inside a WSL distribution, though written as Windows reaches it. */
export function insideWsl(path: string): boolean {
  return WSL_UNC.test(path);
}

/**
 * The same folder as WSL names it, when it is in `distro`'s files; none for
 * another distribution's or a Windows folder.
 */
export function wslPathOf(path: string, distro: string | undefined): string | undefined {
  const match = WSL_UNC.exec(path);
  if (!match || !distro || match[1].toLowerCase() !== distro.toLowerCase()) return undefined;
  return (match[2] ?? "").replaceAll("\\", "/").replace(/\/+$/, "") || "/";
}

const sideIcon = (environment: AgentEnvironment) => environment === "windows" ? "laptop" : "terminal";

/** The sides as a menu, the one chosen ticked; one whose service is not connected greyed, its row connecting it. */
export function SideMenu({ label, sides, side, onChoose, onConnect }: {
  label: string;
  sides: readonly ProjectSide[];
  side: AgentEnvironment;
  onChoose: (side: AgentEnvironment) => void;
  onConnect?: (side: AgentEnvironment) => void;
}) {
  const text = useUiText();
  return <div aria-label={label} className="side-menu" role="menu">
    {sides.map((each) => each.state ? (
      <button aria-label={each.state === "connecting" ? `${each.name} ${text.companion.connecting}` : `${text.connection.sideConnect} ${each.name}`}
        className="side-menu-item unavailable" disabled={each.state === "connecting" || !onConnect}
        key={each.environment} onClick={() => onConnect?.(each.environment)} role="menuitem" type="button">
        <Icon name={sideIcon(each.environment)} size={15} />
        <span className="side-menu-name">{each.name}</span>
        <small>{each.state === "connecting" ? text.companion.connecting : text.companion.disconnected}</small>
        {each.state !== "connecting" && onConnect && <span className="side-menu-connect">{text.connection.sideConnect}</span>}
      </button>
    ) : (
      <button aria-checked={each.environment === side} className="side-menu-item" key={each.environment} onClick={() => onChoose(each.environment)} role="menuitemradio" type="button">
        <Icon name={sideIcon(each.environment)} size={15} />
        <span className="side-menu-name">{each.name}</span>
        {each.detail && <small>{each.detail}</small>}
        {each.environment === side && <span className="side-menu-check"><Icon name="check" size={14} /></span>}
      </button>
    ))}
  </div>;
}

/**
 * The start page's chip before the project: which side the conversation runs
 * on. The project list beside it then holds that side's projects alone.
 */
export function StartSide({ sides, side, disabled, onChoose, onConnect }: {
  sides: readonly ProjectSide[];
  side: AgentEnvironment;
  disabled: boolean;
  onChoose: (side: AgentEnvironment) => void;
  /** Connects a side whose service is not connected; the menu stays open to show it come. */
  onConnect?: (side: AgentEnvironment) => void;
}) {
  const label = useUiText().workspaceHome.sideChoice;
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  useDismissablePopover(rootRef, open, () => setOpen(false));
  const current = sides.find((each) => each.environment === side) ?? sides[0];
  if (!current) return null;
  return <div className="workspace-selector chip start-side" ref={rootRef}>
    <button aria-expanded={open} aria-haspopup="menu" aria-label={`${label}: ${current.name}`} className="workspace-selector-trigger" disabled={disabled}
      onClick={() => setOpen((now) => !now)} title={label} type="button">
      <Icon name={sideIcon(current.environment)} size={14} />
      <span className="workspace-selector-name">{current.name}</span>
      <span aria-hidden="true" className="composer-config-chevron"><Icon name="chevron" size={11} /></span>
    </button>
    {open && <SideMenu label={label} onChoose={(chosen) => { setOpen(false); onChoose(chosen); }} onConnect={onConnect} side={current.environment} sides={sides} />}
  </div>;
}
