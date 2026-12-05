import { API_BASE, normalizePairingCode } from "./gateway";

/** The gateway's production authority policy: an HTTPS Tailscale origin. */
export function desktopOrigin(value: string): string {
  let url: URL;
  try { url = new URL(value.trim()); } catch { throw new Error("Enter the desktop's HTTPS Tailscale address."); }
  const labels = url.hostname.split(".");
  if (url.protocol !== "https:" || !url.hostname.endsWith(".ts.net") || labels.length < 3
    || labels.some((label) => !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label))
    || url.username || url.password || url.pathname !== "/" || url.search || url.hash) {
    throw new Error("Use the desktop's HTTPS Tailscale origin, without a path or login details.");
  }
  return url.origin;
}

/** A pasted desktop link is shown for confirmation before any network call. */
export function pairingLink(value: string): { origin: string; code: string } {
  let url: URL;
  try { url = new URL(value.trim()); } catch { throw new Error("Paste the pairing link from Synchord's phone settings."); }
  const origin = desktopOrigin(`${url.protocol}//${url.host}`);
  if (url.username || url.password || url.search || !["/phone", "/phone/"].includes(url.pathname)) {
    throw new Error("Use a pairing link from Synchord's phone settings.");
  }
  const match = /^#pair=([0-9A-Za-z-]+)$/.exec(url.hash);
  const code = normalizePairingCode(match?.[1] ?? "");
  if (!/^[0-9A-HJKMNP-TV-Z]{12}$/.test(code)) throw new Error("The pairing link has no valid code.");
  return { origin, code };
}

/** Only fixed gateway-relative paths can receive this desktop's pairing token. */
export function gatewayPath(input: RequestInfo | URL): string {
  const path = typeof input === "string" ? input : String(input);
  const resource = path.slice(API_BASE.length);
  const event = /^\/native-push-events\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(resource);
  if (!path.startsWith(`${API_BASE}/`) || (!/^\/[a-z-]+$/.test(resource) && !event)) {
    throw new Error("The request is outside the paired desktop gateway.");
  }
  return path;
}

export function gatewayUrl(origin: string, input: RequestInfo | URL): string {
  return `${desktopOrigin(origin)}${gatewayPath(input)}`;
}

export function pinnedFetch(origin: string, request: typeof fetch): typeof fetch {
  origin = desktopOrigin(origin);
  return async (input, init = {}) => {
    const url = gatewayUrl(origin, input);
    const headers = new Headers(init.headers);
    headers.set("Origin", origin);
    const response = await request(url, { ...init, headers, redirect: "error", credentials: "omit", cache: "no-store" });
    // Expo's native fetch supports redirect:error; the native OkHttp policy
    // also protects the RN fetch fallback and WebSocket upgrades. Fail closed.
    if ((response.status >= 300 && response.status < 400) || response.redirected
      || (response.url && response.url !== url)) throw new Error("The desktop tried to redirect this request.");
    return response;
  };
}
