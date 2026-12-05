import type { DesktopSurface } from "../../src/desktopHostContract";

export const SURFACE_PAGES: Record<DesktopSurface, string> = {
  workbench: "index.html", companion: "companion.html",
};

export function isSurfaceUrl(raw: string, surface: DesktopSurface, devServer?: string): boolean {
  try {
    const url = new URL(raw);
    const base = new URL(devServer ?? "synchord://workbench/");
    return url.protocol === base.protocol && url.host === base.host
      && !url.username && !url.password && url.pathname === `/${SURFACE_PAGES[surface]}`;
  } catch { return false; }
}

/**
 * Where a link followed in the workbench goes: https to the person's own
 * browser; a plain http address -- a local dev server an Agent mentions, one
 * a terminal printed -- to a page of the panel's own, which is there for such
 * previews; anything else nowhere.
 */
export function linkDestination(raw: string): "browser" | "panel" | undefined {
  if (!isWebUrl(raw)) return undefined;
  return new URL(raw).protocol === "https:" ? "browser" : "panel";
}

export function isWebUrl(raw: string): boolean {
  try {
    const url = new URL(raw);
    return (url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password;
  } catch { return false; }
}
