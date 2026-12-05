import { createHash } from "node:crypto";
import { open, readdir, readFile, stat, writeFile } from "node:fs/promises";
import { argv } from "node:process";
import { join, posix, relative, resolve, sep } from "node:path";

/**
 * What a packaged Synchord must contain, and proof that it does.
 *
 * Every delivery so far was checked by hand: run `sha256sum` on a few files,
 * count the assets, and read the numbers back into the handoff. That answers
 * "are these bytes what I think they are" only for the files someone thought to
 * name, and it cannot be repeated by anyone else. This replaces it with a
 * manifest the build writes and anything can re-verify.
 *
 * Two different questions are asked, and the second is the one hand-hashing
 * never covered:
 *
 * 1. **Did any file change?** Every file is hashed, and verification reports
 *    changed, missing and unexpected paths separately.
 * 2. **Is this a complete application?** A package that lost its preloads, its
 *    Linux service or a renderer entry still hashes perfectly against a
 *    manifest generated from the same broken tree. `REQUIRED` is therefore
 *    checked against the tree on disk, not against the manifest.
 *
 * Usage:
 *   node scripts/package-manifest.mjs write  <appDir>
 *   node scripts/package-manifest.mjs verify <appDir>
 */
export const MANIFEST_PATH = "resources/synchord-manifest.json";
export const MANIFEST_FORMAT = "synchord.package.manifest";

/**
 * Files without which the package is not Synchord.
 *
 * The four host bundles because a missing preload leaves a window with no
 * bridge; the renderer entries because each is a real window, and the phone
 * page because the phone gateway serves it; the Linux
 * service because the default Bundled service runs that very file, so a
 * package without one fails to connect out of the box. A Windows package
 * (its executable at the root) also needs the Windows tool's helper, which
 * every Windows desktop offers.
 */
export const REQUIRED = [
  "resources/app/package.json",
  "resources/app/dist-electron/main.cjs",
  "resources/app/dist-electron/preload.workbench.cjs",
  "resources/app/dist-electron/preload.companion.cjs",
  "resources/app/dist/index.html",
  "resources/app/dist/companion.html",
  "resources/app/dist/phone/index.html",
  "resources/agentd-linux",
];

/**
 * Required in a Windows package only: the Windows tool's helper, the
 * icon file the notification area's icon is read from, and the Windows
 * service the Agents run on when they run on Windows itself.
 */
export const REQUIRED_ON_WINDOWS = ["resources/windows-ui.ps1", "resources/icon.ico", "resources/agentd.exe"];

/**
 * Paths that must **not** ship.
 *
 * The renderer is bundled by Vite and the host requires only `electron` and
 * Node built-ins, so a dependency tree in the package is 150 MB of source that
 * nothing loads -- and a sign that the `files` filter stopped working.
 */
export const FORBIDDEN = [/^resources\/app\/node_modules\//];

/** Regular files, and symbolic links (not followed), under `root`. */
async function walk(root, directory = "", found = { files: [], links: [] }) {
  const entries = await readdir(join(root, directory), { withFileTypes: true });
  for (const entry of entries.sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const child = directory ? `${directory}/${entry.name}` : entry.name;
    if (entry.isDirectory()) await walk(root, child, found);
    else if (entry.isSymbolicLink()) found.links.push(child);
    else if (entry.isFile()) found.files.push(child);
  }
  return found;
}

async function digest(path) {
  const hash = createHash("sha256");
  const handle = await open(path, "r");
  try {
    const buffer = Buffer.allocUnsafe(1024 * 1024);
    for (;;) {
      const { bytesRead } = await handle.read(buffer, 0, buffer.length, null);
      if (bytesRead === 0) break;
      hash.update(buffer.subarray(0, bytesRead));
    }
  } finally {
    await handle.close();
  }
  return hash.digest("hex");
}

/**
 * Read the packaged tree, excluding the manifest's own file. Whether a file
 * may be executed is known only where the file system keeps the bit, not on
 * Windows, where it is left out.
 */
export async function readPackage(appDir) {
  const root = resolve(appDir);
  const { files: paths, links } = await walk(root);
  const files = [];
  for (const path of paths.filter((path) => path !== MANIFEST_PATH)) {
    const full = join(root, ...path.split(posix.sep));
    const status = await stat(full);
    files.push({
      path, bytes: status.size, sha256: await digest(full),
      ...(process.platform === "win32" ? {} : { executable: (status.mode & 0o111) !== 0 }),
    });
  }
  return { root, files, links };
}

async function startsWith(path, magic) {
  const handle = await open(path, "r");
  try {
    const buffer = Buffer.alloc(magic.length);
    await handle.read(buffer, 0, magic.length, 0);
    return buffer.toString("binary") === magic;
  } finally {
    await handle.close();
  }
}

const isElf = (path) => startsWith(path, "\x7fELF");

/** Everything wrong with this tree as an application, ignoring hashes. */
export async function checkShape(appDir, files, links = []) {
  const present = new Set(files.map((file) => file.path));
  const problems = [];
  const windows = files.some((file) => !file.path.includes("/") && file.path.toLowerCase().endsWith(".exe"));
  for (const path of [...REQUIRED, ...(windows ? REQUIRED_ON_WINDOWS : [])]) {
    if (!present.has(path)) problems.push(`missing required file: ${path}`);
  }
  for (const file of files) {
    for (const pattern of FORBIDDEN) {
      if (pattern.test(file.path)) problems.push(`unexpected packaged file: ${file.path}`);
    }
  }
  for (const file of files) {
    if (file.bytes === 0) problems.push(`empty packaged file: ${file.path}`);
  }
  const service = files.find((file) => file.path === "resources/agentd-linux");
  if (service && !(await isElf(join(resolve(appDir), "resources", "agentd-linux")))) {
    problems.push("resources/agentd-linux is not a Linux ELF");
  }
  const windowsService = files.find((file) => file.path === "resources/agentd.exe");
  if (windowsService && !(await startsWith(join(resolve(appDir), "resources", "agentd.exe"), "MZ"))) {
    problems.push("resources/agentd.exe is not a Windows executable");
  }
  // A Linux package runs its service in place, so a copy that lost the bit
  // cannot start; a Windows one hands it to WSL, which sets it.
  if (service && !windows && service.executable === false) {
    problems.push("resources/agentd-linux is not executable");
  }
  // Nothing is packaged as a link: one could point anywhere, and a walk that
  // only looked at files never saw it.
  for (const link of links) problems.push(`unexpected symbolic link: ${link}`);
  return problems;
}

/**
 * Application directories this build produced, in order.
 *
 * Shared between the two hooks because they must happen at different moments:
 * completeness is checked as soon as the files are laid down, so an incomplete
 * package fails before anything is archived, while the manifest can only be
 * recorded once the *target* has finished with the directory. On Windows that
 * matters -- NSIS re-signs the executable and drops `elevate.exe` in after
 * `afterPack` returns, so a manifest written there describes a package that no
 * longer exists and fails its own verification.
 */
export const packedAppDirs = [];

export async function writeManifest(appDir, extra = {}) {
  const { root, files, links } = await readPackage(appDir);
  const problems = await checkShape(appDir, files, links);
  if (problems.length > 0) throw new Error(`Refusing to record a manifest for an incomplete package:\n  ${problems.join("\n  ")}`);
  const manifest = {
    format: MANIFEST_FORMAT,
    version: 1,
    createdAt: new Date().toISOString(),
    ...extra,
    totals: { files: files.length, bytes: files.reduce((sum, file) => sum + file.bytes, 0) },
    files,
  };
  await writeFile(join(root, ...MANIFEST_PATH.split(posix.sep)), `${JSON.stringify(manifest, null, 2)}\n`);
  return manifest;
}

export async function verifyManifest(appDir) {
  const root = resolve(appDir);
  let manifest;
  try {
    manifest = JSON.parse(await readFile(join(root, ...MANIFEST_PATH.split(posix.sep)), "utf8"));
  } catch {
    return { ok: false, problems: [`no ${MANIFEST_PATH} in this package`] };
  }
  if (manifest?.format !== MANIFEST_FORMAT || manifest.version !== 1 || !Array.isArray(manifest.files)) {
    return { ok: false, problems: [`${MANIFEST_PATH} is not a Synchord package manifest`] };
  }
  const { files, links } = await readPackage(appDir);
  // The shape is checked against the tree, not the manifest: a manifest written
  // from an already-broken package would otherwise verify perfectly.
  const problems = await checkShape(appDir, files, links);
  const recorded = new Map(manifest.files.map((file) => [file.path, file]));
  const found = new Map(files.map((file) => [file.path, file]));
  for (const [path, file] of recorded) {
    const actual = found.get(path);
    if (!actual) problems.push(`missing: ${path}`);
    else if (actual.sha256 !== file.sha256) problems.push(`changed: ${path}`);
    else if (actual.bytes !== file.bytes) problems.push(`changed size: ${path}`);
  }
  for (const path of found.keys()) if (!recorded.has(path)) problems.push(`unexpected: ${path}`);
  return { ok: problems.length === 0, problems, manifest, counted: files.length };
}

/**
 * Does this installer deliver the application that was verified?
 *
 * The manifest cannot travel inside the installer: it can only be written once
 * the NSIS target has finished re-signing the executable and adding
 * `elevate.exe`, which is after the installer has already been built from the
 * directory. So the installer is checked the other way round -- extract its
 * payload and compare it, file by file, against the manifest of the directory
 * it was built from.
 *
 * The manifest's own file is expected to be absent from the payload for exactly
 * that reason, and that is the only difference allowed.
 */
export async function comparePayload(payloadDir, appDir) {
  const result = await verifyManifest(appDir);
  if (!result.ok) return { ok: false, problems: [`the reference package does not verify: ${result.problems.join("; ")}`] };
  const delivered = await readPackage(payloadDir);
  const payload = new Map(delivered.files.map((file) => [file.path, file]));
  const problems = delivered.links.map((link) => `installer adds a symbolic link: ${link}`);
  for (const file of result.manifest.files) {
    const delivered = payload.get(file.path);
    if (!delivered) problems.push(`installer omits: ${file.path}`);
    else if (delivered.sha256 !== file.sha256) problems.push(`installer delivers a different ${file.path}`);
  }
  const expected = new Set(result.manifest.files.map((file) => file.path));
  for (const path of payload.keys()) {
    if (!expected.has(path) && path !== MANIFEST_PATH) problems.push(`installer adds: ${path}`);
  }
  return { ok: problems.length === 0, problems, compared: result.manifest.files.length };
}

const invoked = argv[1] && resolve(argv[1]).split(sep).join("/").endsWith("scripts/package-manifest.mjs");
if (invoked) {
  const [, , mode, appDir, second] = argv;
  if (!appDir || !["write", "verify", "payload"].includes(mode) || (mode === "payload" && !second)) {
    console.error("usage: node scripts/package-manifest.mjs <write|verify> <appDir>\n       node scripts/package-manifest.mjs payload <payloadDir> <appDir>");
    process.exitCode = 2;
  } else if (mode === "payload") {
    const result = await comparePayload(appDir, second);
    if (result.ok) console.log(`installer payload matches all ${result.compared} packaged files`);
    else {
      console.error(`installer payload does not match the package:\n  ${result.problems.join("\n  ")}`);
      process.exitCode = 1;
    }
  } else if (mode === "write") {
    const appPackage = JSON.parse(await readFile(join(resolve(appDir), "resources", "app", "package.json"), "utf8"));
    const manifest = await writeManifest(appDir, { product: appPackage.name, appVersion: appPackage.version });
    console.log(`recorded ${manifest.totals.files} files, ${manifest.totals.bytes} bytes`);
  } else {
    const result = await verifyManifest(appDir);
    if (result.ok) console.log(`verified ${result.counted} files against ${MANIFEST_PATH}`);
    else {
      console.error(`package verification failed:\n  ${result.problems.join("\n  ")}`);
      process.exitCode = 1;
    }
  }
}
