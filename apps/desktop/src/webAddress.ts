/**
 * What the user typed in an address bar, as the page to open: an address as
 * it is, a bare host with https (http for this computer and private networks,
 * where local servers rarely have certificates), and anything else searched.
 */
const SEARCH = "https://www.google.com/search?q=";

const LOCAL_HOST = /^(localhost|127(?:\.\d{1,3}){3}|0\.0\.0\.0|\[::1\]|10(?:\.\d{1,3}){3}|192\.168(?:\.\d{1,3}){2}|172\.(?:1[6-9]|2\d|3[01])(?:\.\d{1,3}){2})(?::\d+)?(?:[/?#]|$)/i;
const HOST_LIKE = /^[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+(?::\d+)?(?:[/?#]\S*)?$/u;

export function addressToUrl(input: string): string | undefined {
  const text = input.trim();
  if (!text) return undefined;
  if (/^https?:\/\//i.test(text)) return webOnly(text);
  if (!/\s/.test(text)) {
    if (LOCAL_HOST.test(text)) return webOnly(`http://${text}`);
    // A scheme other than the web's is not an address to open here.
    if (/^[a-z][a-z0-9+.-]*:/i.test(text) && !/^[^:]+:\d/.test(text)) return undefined;
    if (HOST_LIKE.test(text)) return webOnly(`https://${text}`);
  }
  return SEARCH + encodeURIComponent(text);
}

/**
 * An address as typed, never a search for it: what a bookmark goes to. The
 * same reading as the address bar's otherwise.
 */
export function directAddress(input: string): string | undefined {
  const text = input.trim();
  if (!text) return undefined;
  if (/^https?:\/\//i.test(text)) return webOnly(text);
  if (/\s/.test(text)) return undefined;
  if (LOCAL_HOST.test(text)) return webOnly(`http://${text}`);
  return HOST_LIKE.test(text) ? webOnly(`https://${text}`) : undefined;
}

function webOnly(value: string): string | undefined {
  try {
    const url = new URL(value);
    if ((url.protocol !== "https:" && url.protocol !== "http:") || url.username || url.password) return undefined;
    return url.href;
  } catch {
    return undefined;
  }
}

/** How a page is named when it has no title yet: its host, or the address. */
export function pageName(url: string, title?: string): string {
  if (title?.trim()) return title.trim();
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
}
