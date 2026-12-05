import { packedAppDirs, writeManifest } from "./package-manifest.mjs";

/**
 * Record what was actually delivered, after every target is done with it.
 *
 * Deliberately not in `afterPack`: the Windows NSIS target re-signs the
 * executable and adds `elevate.exe` after that hook returns, so a manifest
 * written there fails its own verification on the very package it describes.
 * Measured, not assumed -- a build did exactly that.
 *
 * Returning an empty array tells electron-builder no further artifacts were
 * produced; the manifest lives inside the application directory it describes.
 */
export default async function afterAllArtifactBuild() {
  for (const packed of packedAppDirs.splice(0)) {
    const manifest = await writeManifest(packed.appOutDir, {
      product: packed.product,
      appVersion: packed.appVersion,
      platform: packed.platform,
      arch: packed.arch,
    });
    console.log(`  • package manifest  ${manifest.totals.files} files, ${manifest.totals.bytes} bytes in ${packed.appOutDir}`);
  }
  return [];
}
