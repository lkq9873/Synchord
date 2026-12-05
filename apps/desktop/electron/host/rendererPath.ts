import { posix, win32 } from "node:path";

type Paths = typeof posix;

/**
 * The file under the renderer root that a `synchord://workbench/` path names.
 *
 * Only a relative path that stays inside the root is one. On Windows a path
 * naming a drive (`D:\x`, or `D:x`, relative to that drive) or a share
 * (`\\server\share`) resolves outside the root without any `..`, and
 * `relative` then answers with that absolute path, which a `..` check alone
 * let through.
 */
export function rendererFile(
  root: string,
  pathname: string,
  paths: Paths = process.platform === "win32" ? win32 : posix,
): { file: string } | { status: 400 | 403 } {
  let requested: string;
  try {
    requested = decodeURIComponent(pathname).replace(/^\//, "") || "index.html";
  } catch {
    return { status: 400 };
  }
  // The workbench asks for its files with forward slashes only: a backslash,
  // a root, a drive or a NUL is never one of them.
  if (/[\\\0]/.test(requested) || paths.isAbsolute(requested) || /^[a-zA-Z]:/.test(requested)) {
    return { status: 403 };
  }
  const file = paths.resolve(root, requested);
  const inside = paths.relative(root, file);
  if (inside === "" || inside.startsWith("..") || paths.isAbsolute(inside)) return { status: 403 };
  return { file };
}
