import type { PackedAppDir } from "./package-manifest.d.mts";

/** electron-builder's `afterPack` context, reduced to what the hook reads. */
export interface AfterPackContext {
  appOutDir: string;
  electronPlatformName: string;
  arch: number;
  packager: { appInfo: { productName: string; version: string } };
}

declare function afterPack(context: AfterPackContext): Promise<void>;
export default afterPack;
export type { PackedAppDir };
