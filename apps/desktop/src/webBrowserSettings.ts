import { useSyncExternalStore } from "react";

import type { WebBrowserSettings } from "./desktopHostContract";
import { invokeHost } from "./desktopHost";

/**
 * The built-in browser's settings as the workbench knows them: read from the host once, changed through it, and shared by
 * everything that shows or follows them -- a page's menu, Settings, the links
 * of a conversation. Undefined where there is no host to keep them.
 */
let current: WebBrowserSettings | undefined;
let asked = false;
const listeners = new Set<() => void>();

function publish(next: unknown): void {
  const value = next as Partial<WebBrowserSettings> | null;
  // A host that does not know them answers something else: none, then.
  if (typeof value?.linksInPanel !== "boolean" || typeof value.cookiesUntilQuit !== "boolean" || !Array.isArray(value.agentSites)) return;
  current = value as WebBrowserSettings;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (!asked) {
    asked = true;
    invokeHost("webBrowserSettings", undefined).then(publish, () => { asked = false; });
  }
  return () => { listeners.delete(listener); };
}

export function useWebBrowserSettings(): WebBrowserSettings | undefined {
  return useSyncExternalStore(subscribe, () => current, () => current);
}

export async function changeWebBrowserSettings(change: Partial<WebBrowserSettings>): Promise<void> {
  publish(await invokeHost("setWebBrowserSettings", change));
}

/** Forgets what was read: for tests, each with a host of its own. */
export function resetWebBrowserSettings(): void {
  current = undefined;
  asked = false;
}
