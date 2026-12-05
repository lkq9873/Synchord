import type { WebAppId } from "./desktopHostContract";

/**
 * The vendors' web apps, in the order a new tab's bookmarks start
 * with them. Their names are the vendors' own and stay as they are in every
 * language; `url` is where each app's tab starts, the host's `WEB_APP_URLS`.
 */
export const WEB_APPS: ReadonlyArray<{ id: WebAppId; name: string; site: string; url: string }> = [
  { id: "chatgpt", name: "ChatGPT", site: "chatgpt.com", url: "https://chatgpt.com/" },
  { id: "claude", name: "Claude", site: "claude.ai", url: "https://claude.ai/" },
  { id: "gemini", name: "Gemini", site: "gemini.google.com", url: "https://gemini.google.com/" },
  { id: "grok", name: "Grok", site: "grok.com", url: "https://grok.com/" },
  { id: "meta", name: "Meta AI", site: "meta.ai", url: "https://www.meta.ai/" },
];

export function webAppName(id: WebAppId): string {
  return WEB_APPS.find((app) => app.id === id)?.name ?? id;
}
