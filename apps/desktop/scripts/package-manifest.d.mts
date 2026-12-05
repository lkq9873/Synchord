/** Types for the packaging script, which runs as plain Node during a build. */
export interface ManifestFile {
  path: string;
  bytes: number;
  sha256: string;
  /** Whether it may be executed, where the file system says (not on Windows). */
  executable?: boolean;
}

export interface PackageManifest {
  format: "synchord.package.manifest";
  version: 1;
  createdAt: string;
  product?: string;
  appVersion?: string;
  platform?: string;
  arch?: number;
  totals: { files: number; bytes: number };
  files: ManifestFile[];
}

export interface PackedAppDir {
  appOutDir: string;
  product: string;
  appVersion: string;
  platform: string;
  arch: number;
}

export declare const MANIFEST_PATH: string;
export declare const MANIFEST_FORMAT: string;
export declare const REQUIRED: string[];
export declare const REQUIRED_ON_WINDOWS: readonly string[];
export declare const FORBIDDEN: RegExp[];
export declare const packedAppDirs: PackedAppDir[];
export declare function readPackage(appDir: string): Promise<{ root: string; files: ManifestFile[]; links: string[] }>;
export declare function checkShape(appDir: string, files: ManifestFile[], links?: string[]): Promise<string[]>;
export declare function writeManifest(appDir: string, extra?: Record<string, unknown>): Promise<PackageManifest>;
export declare function verifyManifest(
  appDir: string,
): Promise<{ ok: boolean; problems: string[]; manifest?: PackageManifest; counted?: number }>;
export declare function comparePayload(
  payloadDir: string,
  appDir: string,
): Promise<{ ok: boolean; problems: string[]; compared?: number }>;
