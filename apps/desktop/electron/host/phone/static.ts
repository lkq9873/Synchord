import { constants } from "node:fs";
import { lstat, open } from "node:fs/promises";
import { extname, join } from "node:path";

import { PhoneError } from "./policy";

const PLACEHOLDER = Buffer.from(`<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Synchord phone</title></head><body><h1>Synchord phone</h1>
<p>The phone UI is not installed yet. Pairing and the gateway are available to the phone app when it is built.</p>
</body></html>\n`);
const MIME: Record<string, string> = {
  ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8",
  ".webmanifest": "application/manifest+json; charset=utf-8", ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml", ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg",
  ".gif": "image/gif", ".webp": "image/webp", ".ico": "image/x-icon", ".woff2": "font/woff2",
};
export interface PhoneAsset { body: Buffer; headers: Record<string, string> }

function missing(): never { throw new PhoneError(404, "not_found", "The phone resource was not found."); }

/** Static files never fall through to desktop files or a generic SPA route. */
export async function phoneAsset(root: string, path: string, head = false): Promise<PhoneAsset> {
  if (!path.startsWith("/phone/")) return missing();
  const relative = path === "/phone/" ? "index.html" : path.slice("/phone/".length);
  const parts = relative.split("/");
  if (parts.some((part) => !part || part.startsWith(".") || /[<>:"|?*\\]/.test(part) || /[. ]$/.test(part))) return missing();
  const headers: Record<string, string> = {
    "Content-Type": MIME[extname(relative).toLowerCase()] ?? "application/octet-stream",
    "Cache-Control": "no-cache",
  };
  if (relative === "sw.js") headers["Service-Worker-Allowed"] = "/phone/";
  // Only obvious content hashes get an immutable response; manifests/workers
  // and entry pages always revalidate, even when renamed to include a hash.
  if (parts[0] === "assets" && /[.-][a-f0-9]{8,}[.-]/i.test(parts.at(-1)!)
    && ![".html", ".webmanifest"].includes(extname(relative))) {
    headers["Cache-Control"] = "public, max-age=31536000, immutable";
  }
  try {
    let stat;
    try { stat = await lstat(root); } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT" && relative === "index.html") {
        return { body: head ? Buffer.alloc(0) : PLACEHOLDER, headers: { ...headers, "Content-Length": String(PLACEHOLDER.length) } };
      }
      return missing();
    }
    if (!stat.isDirectory() || stat.isSymbolicLink()) return missing();
    let file = root;
    for (let i = 0; i < parts.length; i += 1) {
      file = join(file, parts[i]);
      const component = await lstat(file);
      if (component.isSymbolicLink() || (i < parts.length - 1 ? !component.isDirectory() : !component.isFile())) return missing();
    }
    const handle = await open(file, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
    try {
      const fileStat = await handle.stat();
      if (!fileStat.isFile() || fileStat.size > 32 * 1024 * 1024) return missing();
      headers["Content-Length"] = String(fileStat.size);
      return { headers, body: head ? Buffer.alloc(0) : await handle.readFile() };
    } finally { await handle.close(); }
  } catch { return missing(); }
}

const PAIR_QUERY = /^\?pair=([0-9A-HJKMNP-TV-Z]{12})$/;

/**
 * The page, whose manifest link already carries a pairing code when it is
 * asked for with one (`/phone/?pair=<code>`, where an iPhone's Safari opened
 * from the QR link reloads itself). iOS may read the manifest before any
 * script runs, so the link has to name the code from the first byte;
 * otherwise it is `index.html` as it is. Never stored by a cache.
 */
export async function pageAsset(root: string, query: string, head = false): Promise<PhoneAsset> {
  const code = PAIR_QUERY.exec(query)?.[1];
  const plain = await phoneAsset(root, "/phone/", head && !code);
  if (!code) return plain;
  const html = plain.body.toString("utf8");
  const carried = html.replace(/(<link rel="manifest" href=")([^"?#]+)(")/, `$1$2?pair=${code}$3`);
  if (carried === html) return { ...plain, body: head ? Buffer.alloc(0) : plain.body };
  const body = Buffer.from(carried);
  return {
    headers: { ...plain.headers, "Cache-Control": "no-store", "Content-Length": String(body.length) },
    body: head ? Buffer.alloc(0) : body,
  };
}

/**
 * The manifest, whose start page carries a pairing code when the page asks
 * (`?pair=<code>`). An iPhone's Home Screen app starts from the manifest's
 * `start_url`, with storage of its own, so Safari opened from the QR link
 * hands the code on and the installed app pairs itself. The
 * code is only copied, never checked here: this request carries no
 * authorization, and an answer that told codes apart would test them.
 */
export async function manifestAsset(root: string, query: string, head = false): Promise<PhoneAsset> {
  const plain = await phoneAsset(root, "/phone/manifest.webmanifest", head);
  const code = PAIR_QUERY.exec(query)?.[1];
  if (!code) return plain;
  const file = head ? await phoneAsset(root, "/phone/manifest.webmanifest") : plain;
  let manifest: unknown;
  try { manifest = JSON.parse(file.body.toString("utf8")); } catch { return missing(); }
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) return missing();
  const body = Buffer.from(JSON.stringify({ ...manifest, start_url: `/phone/#pair=${code}` }));
  return {
    headers: { ...plain.headers, "Cache-Control": "no-store", "Content-Length": String(body.length) },
    body: head ? Buffer.alloc(0) : body,
  };
}

