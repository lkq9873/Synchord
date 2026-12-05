import { checkShape, packedAppDirs, readPackage } from "./package-manifest.mjs";

/**
 * Refuse an incomplete application before anything is archived.
 *
 * This is the earliest moment the packaged files exist, which is the right
 * place to find a missing preload or an absent Linux service: the build stops
 * instead of producing an installer nobody can tell is broken. The manifest
 * itself is recorded later, once the target has stopped modifying the
 * directory.
 */
export default async function afterPack(context) {
  const problems = await checkShape(context.appOutDir, (await readPackage(context.appOutDir)).files);
  if (problems.length > 0) {
    throw new Error(`Refusing to package an incomplete application:\n  ${problems.join("\n  ")}`);
  }
  packedAppDirs.push({
    appOutDir: context.appOutDir,
    product: context.packager.appInfo.productName,
    appVersion: context.packager.appInfo.version,
    platform: context.electronPlatformName,
    arch: context.arch,
  });
}
