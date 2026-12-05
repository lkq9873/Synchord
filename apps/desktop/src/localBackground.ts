import { fitLocalRasterFile, type LocalImage } from "./localMedia";

const BACKGROUND_KEY = "synchord.desktop.background.v1";
const MAX_SOURCE_BYTES = 16 * 1024 * 1024;
const MAX_OUTPUT_BYTES = 2_500_000;
const MAX_WIDTH = 3840;
const MAX_HEIGHT = 2160;
const MAX_DOCUMENT = 3_500_000;
// The crop the user chooses is re-encoded at this size. The workbench paints it
// behind everything at 0.46 opacity, so a 4K re-encode buys nothing the store
// can afford; these bounds keep the document inside MAX_OUTPUT_BYTES at a
// quality the ladder rarely has to walk down from.
const CROP_MAX_WIDTH = 2560;
const CROP_MAX_HEIGHT = 1440;

interface BackgroundDocument {
  schemaVersion: 1;
  mimeType: LocalImage["mimeType"];
  width: number;
  height: number;
  dataUrl: string;
  /**
   * How much of the picture shows through the veil, in percent (a document from before has none and shows the default).
   */
  visibility?: number;
}

/** The picture's share, from faint to nearly bare; the rest is the theme's veil. */
export const BACKGROUND_VISIBILITY = { min: 15, max: 85, step: 5, default: 45 } as const;

function validVisibility(value: unknown): value is number {
  return Number.isInteger(value) && (value as number) >= BACKGROUND_VISIBILITY.min && (value as number) <= BACKGROUND_VISIBILITY.max;
}

function object(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function storageOrUndefined(): Storage | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

function bytes(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

export function validDocument(value: unknown): value is BackgroundDocument {
  if (!object(value) || value.schemaVersion !== 1) return false;
  const keys = Object.keys(value);
  if (!keys.every((key) => ["schemaVersion", "mimeType", "width", "height", "dataUrl", "visibility"].includes(key))) return false;
  if (keys.length !== ("visibility" in value ? 6 : 5) || ("visibility" in value && !validVisibility(value.visibility))) return false;
  return (value.mimeType === "image/png" || value.mimeType === "image/jpeg" || value.mimeType === "image/webp")
    && Number.isInteger(value.width) && Number.isInteger(value.height)
    && (value.width as number) >= 1 && (value.width as number) <= MAX_WIDTH
    && (value.height as number) >= 1 && (value.height as number) <= MAX_HEIGHT
    && typeof value.dataUrl === "string"
    && value.dataUrl.startsWith(`data:${value.mimeType};base64,`)
    && bytes(value.dataUrl) <= MAX_DOCUMENT;
}

export function readLocalBackground(storage = storageOrUndefined()): LocalImage | undefined {
  if (!storage) return undefined;
  try {
    const raw = storage.getItem(BACKGROUND_KEY);
    if (!raw || bytes(raw) > MAX_DOCUMENT) return undefined;
    const value: unknown = JSON.parse(raw);
    if (!validDocument(value)) return undefined;
    return { mimeType: value.mimeType, width: value.width, height: value.height, dataUrl: value.dataUrl };
  } catch {
    return undefined;
  }
}

/** How much of the stored picture shows; the default without one. */
export function readBackgroundVisibility(storage = storageOrUndefined()): number {
  try {
    const raw = storage?.getItem(BACKGROUND_KEY);
    const value: unknown = raw ? JSON.parse(raw) : undefined;
    return validDocument(value) && value.visibility !== undefined ? value.visibility : BACKGROUND_VISIBILITY.default;
  } catch {
    return BACKGROUND_VISIBILITY.default;
  }
}

/** Keeps a new visibility with the stored picture; false without one. */
export function writeBackgroundVisibility(visibility: number, storage = storageOrUndefined()): boolean {
  const image = readLocalBackground(storage);
  if (!image || !validVisibility(visibility)) return false;
  return writeLocalBackground(image, storage, visibility);
}

export function writeLocalBackground(image: LocalImage, storage = storageOrUndefined(), visibility?: number): boolean {
  if (!storage) return false;
  const document: BackgroundDocument = { schemaVersion: 1, ...image };
  if (visibility !== undefined) document.visibility = visibility;
  const serialized = JSON.stringify(document);
  if (!validDocument(document) || bytes(serialized) > MAX_DOCUMENT) return false;
  try { storage.setItem(BACKGROUND_KEY, serialized); return true; } catch { return false; }
}

export function clearLocalBackground(storage = storageOrUndefined()): void {
  storage?.removeItem(BACKGROUND_KEY);
}

/**
 * The window's shape, as width over height, clamped to what a crop can express.
 */
export function backgroundAspect(width: number, height: number): number {
  if (!(width > 0) || !(height > 0)) return 16 / 9;
  return Math.max(0.5, Math.min(3, width / height));
}

export function backgroundCropOutput(aspect: number): { width: number; height: number; maxOutputBytes: number } {
  const width = Math.min(CROP_MAX_WIDTH, CROP_MAX_HEIGHT * aspect);
  return { width: Math.max(1, Math.round(width)), height: Math.max(1, Math.round(width / aspect)), maxOutputBytes: MAX_OUTPUT_BYTES };
}

/**
 * Decode and down-fit a chosen file without storing it, so the user can pick
 * the region first. Storing happens in writeLocalBackground once they accept.
 */
export function readBackgroundSource(file: File): Promise<LocalImage | undefined> {
  return fitLocalRasterFile(file, { maxSourceBytes: MAX_SOURCE_BYTES, maxWidth: MAX_WIDTH, maxHeight: MAX_HEIGHT, maxOutputBytes: MAX_OUTPUT_BYTES });
}

export function applyLocalBackground(image: LocalImage | undefined, root: HTMLElement = document.documentElement, visibility = readBackgroundVisibility()): void {
  if (!image) {
    root.style.removeProperty("--workbench-background-image");
    root.style.removeProperty("--background-veil");
    return;
  }
  root.style.setProperty("--workbench-background-image", `url("${image.dataUrl}")`);
  // The theme's veil over the picture: what the picture does not show.
  root.style.setProperty("--background-veil", `${100 - visibility}%`);
}
