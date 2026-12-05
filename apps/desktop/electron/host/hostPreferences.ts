import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

import type { AgentEnvironmentChoice } from "../../src/desktopHostContract";
import { chromeColors, type ChromeColors } from "./windowChrome";

/**
 * What the host itself needs to know before any window has loaded: it
 * decides what the service is told on connecting. Kept in the app's data
 * folder (`host-preferences.json`), beside the rest of the host's state.
 */
export interface HostPreferences {
  /** Offer the Windows tool to the Agents; on unless switched off. */
  windowsTool: boolean;
  /**
   * Closing the workbench leaves Synchord running behind its icon in the
   * notification area (Windows). It replaced `minimizeToTray` on 2026-10-07;
   * a file that still holds that one is read without it.
   */
  closeToTray: boolean;
  /**
   * Antigravity's browser subagent's browser shows its window; otherwise it
   * runs headless (headless unless switched on).
   */
  agentBrowserWindow: boolean;
  /**
   * Where a Windows desktop runs the Agents; absent
   * until the workbench has settled it, and read as WSL until then.
   */
  agentEnvironment?: AgentEnvironmentChoice;
  /** The distribution the last WSL service ran in, WSL's default then included. */
  wslDistro?: string;
  /**
   * The colours the page last gave Windows' three buttons, with nothing
   * veiling it: what the next window starts with (`firstChromeColors`).
   */
  windowChrome?: ChromeColors;
}

const DEFAULTS: HostPreferences = { windowsTool: true, closeToTray: true, agentBrowserWindow: false };

export class HostPreferencesStore {
  private value: HostPreferences;

  constructor(private readonly path: string) {
    this.value = read(path);
  }

  get(): HostPreferences {
    return { ...this.value };
  }

  set(change: Partial<HostPreferences>): HostPreferences {
    this.value = { ...this.value, ...change };
    // Written whole and then moved into place, so a crash cannot leave half.
    mkdirSync(dirname(this.path), { recursive: true });
    const temporary = `${this.path}.tmp`;
    writeFileSync(temporary, `${JSON.stringify(this.value)}\n`);
    renameSync(temporary, this.path);
    return this.get();
  }
}

/** The saved preferences; anything unreadable or unknown is the default. */
function read(path: string): HostPreferences {
  try {
    const saved: unknown = JSON.parse(readFileSync(path, "utf8"));
    const field = (key: "windowsTool" | "closeToTray" | "agentBrowserWindow") => {
      const value = saved && typeof saved === "object" ? (saved as Record<string, unknown>)[key] : undefined;
      return typeof value === "boolean" ? value : DEFAULTS[key];
    };
    const record = saved && typeof saved === "object" ? saved as Record<string, unknown> : {};
    const environment = ["wsl", "windows", "ask"].includes(record.agentEnvironment as string) ? record.agentEnvironment as AgentEnvironmentChoice : undefined;
    const distro = typeof record.wslDistro === "string" && /^[^\0\r\n]{1,128}$/.test(record.wslDistro) ? record.wslDistro : undefined;
    const chrome = chromeColors(record.windowChrome);
    return {
      windowsTool: field("windowsTool"), closeToTray: field("closeToTray"), agentBrowserWindow: field("agentBrowserWindow"),
      ...(environment ? { agentEnvironment: environment } : {}),
      ...(distro ? { wslDistro: distro } : {}),
      ...(chrome ? { windowChrome: chrome } : {}),
    };
  } catch {
    return { ...DEFAULTS };
  }
}
