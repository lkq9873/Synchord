import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

import type { WebBrowserSettings } from "../../src/desktopHostContract";
import { isWebUrl } from "./surfacePolicy";

/**
 * The built-in browser's own settings (from Claude
 * desktop's browser menu): a link followed in a conversation opens as a page
 * of the panel; the pages' cookies kept only until Synchord quits; the sites
 * the Agent is always allowed on, in every conversation. Kept in the app's
 * data folder (`web-browser.json`); the host needs the cookies' before any
 * page opens, and the sites' when the Agent's browser asks.
 */
export const MAX_AGENT_SITES = 200;

const DEFAULTS: WebBrowserSettings = { linksInPanel: true, cookiesUntilQuit: false, agentSites: [] };

/** A site as kept: an http(s) origin, nothing after it. */
export function agentSite(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length > 512 || !isWebUrl(value)) return undefined;
  const origin = new URL(value).origin;
  return origin === value ? origin : undefined;
}

export class WebBrowserSettingsStore {
  private value: WebBrowserSettings;

  constructor(private readonly path: string) {
    this.value = read(path);
  }

  get(): WebBrowserSettings {
    return { ...this.value, agentSites: [...this.value.agentSites] };
  }

  /** A change as the person made it; anything that is not one is refused whole. */
  set(change: unknown): WebBrowserSettings {
    const request = change && typeof change === "object" ? change as Record<string, unknown> : undefined;
    if (!request) throw new Error("The browser's settings take an object.");
    const next = { ...this.value };
    for (const key of ["linksInPanel", "cookiesUntilQuit"] as const) {
      if (request[key] === undefined) continue;
      if (typeof request[key] !== "boolean") throw new Error(`The browser's ${key} is a boolean.`);
      next[key] = request[key];
    }
    if (request.agentSites !== undefined) {
      const sites = Array.isArray(request.agentSites) ? request.agentSites.map(agentSite) : [undefined];
      if (sites.length > MAX_AGENT_SITES || !sites.every((site): site is string => site !== undefined)) throw new Error("The Agent's sites are http(s) origins.");
      next.agentSites = [...new Set(sites)];
    }
    this.write(next);
    return this.get();
  }

  allows(site: string): boolean {
    return this.value.agentSites.includes(site);
  }

  /** The site allowed from an approval: newest first, the oldest past the limit dropped. */
  allow(site: string): void {
    const kept = agentSite(site);
    if (!kept || this.allows(kept)) return;
    this.write({ ...this.value, agentSites: [kept, ...this.value.agentSites].slice(0, MAX_AGENT_SITES) });
  }

  /** Written whole and then moved into place, so a crash cannot leave half. */
  private write(next: WebBrowserSettings): void {
    mkdirSync(dirname(this.path), { recursive: true });
    const temporary = `${this.path}.tmp`;
    writeFileSync(temporary, `${JSON.stringify(next)}\n`);
    renameSync(temporary, this.path);
    this.value = next;
  }
}

/** The saved settings; anything unreadable is the default, a bad site is dropped. */
function read(path: string): WebBrowserSettings {
  try {
    const saved: unknown = JSON.parse(readFileSync(path, "utf8"));
    const record = saved && typeof saved === "object" ? saved as Record<string, unknown> : {};
    const flag = (key: "linksInPanel" | "cookiesUntilQuit") => typeof record[key] === "boolean" ? record[key] as boolean : DEFAULTS[key];
    const sites = Array.isArray(record.agentSites) ? record.agentSites.map(agentSite).filter((site): site is string => site !== undefined) : [];
    return { linksInPanel: flag("linksInPanel"), cookiesUntilQuit: flag("cookiesUntilQuit"), agentSites: [...new Set(sites)].slice(0, MAX_AGENT_SITES) };
  } catch {
    return { ...DEFAULTS, agentSites: [] };
  }
}
