import { randomUUID } from "expo-crypto";
import { getPendingResultAsync, launchImageLibraryAsync } from "expo-image-picker";
import { ImageManipulator, SaveFormat } from "expo-image-manipulator";
import { File, Paths } from "expo-file-system";
import { Image } from "react-native";
import { PHONE_IMAGE_LIMITS, type PhoneImageAttachment } from "../../../desktop/src/phoneContract";
import { fitted } from "../../../desktop/src/phone/images";
import { imageByteCount, PhoneImageError, phoneImages, photoName } from "../../../../packages/phone-client/images";

export type PickedPhoto = { id: string; bytes: number; attachment: PhoneImageAttachment };
export type ComposerDraft = { prompt: string; photos: PickedPhoto[] };
let selecting = false;

function cached(uri: string): boolean {
  const location = new URL(uri), cache = new URL(Paths.cache.uri);
  return location.protocol === "file:" && location.host === cache.host && location.pathname.startsWith(`${cache.pathname.replace(/\/$/, "")}/`);
}
function removeCopy(uri: string): void {
  // Only the native SDK's copies inside this app's cache, never originals in
  // the media provider. Cleanup failure does not discard a valid photo draft.
  try { if (cached(uri)) new File(uri).delete(); } catch { /* OS cache eviction remains available. */ }
}

/** A second picker while the first is still closing; said in the person's words. */
export class PhotoPickerBusy extends Error {
  constructor() { super("A picture selection is still finishing."); this.name = "PhotoPickerBusy"; }
}

/** One still photo per picker, so a provider cannot put eight unbounded image
 * buffers into JS at once. Only a user-selected SDK result is a source URI. */
export async function selectPhoto(): Promise<PickedPhoto | undefined> {
  if (selecting) throw new PhotoPickerBusy();
  selecting = true;
  try { return await pickPhoto(); } finally { selecting = false; }
}
async function pickPhoto(): Promise<PickedPhoto | undefined> {
  const picked = await launchImageLibraryAsync({ mediaTypes: ["images"], allowsMultipleSelection: false,
    allowsEditing: false, quality: 1, base64: false, exif: false, legacy: false });
  if (picked.canceled) return undefined;
  const asset = picked.assets[0];
  if (!asset) throw new PhoneImageError("unreadable");
  return normalizePhoto(asset);
}

/** Android fallback only: never opens the selector or chooses a target. */
export async function recoverPhoto(): Promise<PickedPhoto | undefined> {
  const result = await getPendingResultAsync();
  if (!result) return undefined;
  if (!("canceled" in result)) throw new PhoneImageError("unreadable");
  if (result.canceled) return undefined;
  if (result.assets.length !== 1) throw new PhoneImageError("unreadable");
  return normalizePhoto(result.assets[0]);
}

/** Only Android's granted content URI is accepted, never a shared URL or path.
 * Copy first so later draft use does not depend on a provider's temporary grant. */
export async function importSharedPhoto(uri: string, mimeType: string, index: number): Promise<PickedPhoto> {
  const location = new URL(uri);
  if (location.protocol !== "content:" || !location.hostname || location.username || location.password || location.hash
    || !mimeType.startsWith("image/")) throw new PhoneImageError("unreadable");
  const original = new File(uri);
  // Provider input may be larger than the transmitted result. Refuse unknown
  // or excessive size before copying/decoding; check the actual copy again.
  const limit = 32 * 1024 * 1024, size = original.size;
  if (!Number.isSafeInteger(size) || size <= 0) throw new PhoneImageError("unreadable");
  if (size > limit) throw new PhoneImageError("tooLarge");
  const extension = mimeType === "image/png" ? "png" : "jpg";
  const copy = new File(Paths.cache, `SynchordShare-${randomUUID()}.${extension}`);
  try {
    await original.copy(copy);
    if (!Number.isSafeInteger(copy.size) || copy.size <= 0) throw new PhoneImageError("unreadable");
    if (copy.size > limit) throw new PhoneImageError("tooLarge");
    const { width, height } = await new Promise<{ width: number; height: number }>((resolve, reject) => {
      Image.getSize(copy.uri, (width, height) => resolve({ width, height }), reject);
    });
    if (!Number.isSafeInteger(width) || !Number.isSafeInteger(height) || width <= 0 || height <= 0 || width * height > 64_000_000) throw new PhoneImageError("tooLarge");
    return await normalizePhoto({ uri: copy.uri, type: "image", width, height, mimeType, fileName: `shared-photo-${index + 1}.${extension}` }, false);
  } finally { removeCopy(copy.uri); }
}

async function normalizePhoto(asset: { uri: string; type?: string | null; width: number; height: number; mimeType?: string; fileName?: string | null }, removeSource = true): Promise<PickedPhoto> {
  let context: ReturnType<typeof ImageManipulator.manipulate> | undefined;
  let rendered: Awaited<ReturnType<NonNullable<typeof context>["renderAsync"]>> | undefined;
  try {
    if (!cached(asset.uri) || asset.type === "video" || !Number.isFinite(asset.width) || !Number.isFinite(asset.height)
      || asset.width <= 0 || asset.height <= 0) throw new PhoneImageError("unreadable");
    context = ImageManipulator.manipulate(asset.uri);
    // PNG stays lossless and transparent; other inputs become a still JPEG.
    // Provider fileSize/MIME can describe the original rather than the result.
    const mime = asset.mimeType === "image/png" ? "image/png" : "image/jpeg";
    const size = fitted(asset.width, asset.height);
    context.resize(size); rendered = await context.renderAsync();
    if (!Number.isFinite(rendered.width) || !Number.isFinite(rendered.height) || rendered.width <= 0 || rendered.height <= 0) throw new PhoneImageError("unreadable");
    // Verify actual decoded dimensions, including rotated provider metadata.
    if (rendered.width > 2048 || rendered.height > 2048) {
      const actual = fitted(rendered.width, rendered.height);
      rendered.release(); rendered = undefined; context.resize(actual); rendered = await context.renderAsync();
      if (!Number.isFinite(rendered.width) || !Number.isFinite(rendered.height) || rendered.width <= 0 || rendered.height <= 0 || rendered.width > 2048 || rendered.height > 2048) throw new PhoneImageError("unreadable");
    }
    for (const quality of mime === "image/png" ? [1, 0.5, 0.25] : [0.85, 0.7, 0.55]) {
      if (mime === "image/png" && quality < 1) {
        const smaller = { width: Math.max(1, Math.round(size.width * quality)), height: Math.max(1, Math.round(size.height * quality)) };
        rendered.release(); rendered = undefined; context.resize(smaller); rendered = await context.renderAsync();
      }
      const saved = await rendered.saveAsync({ format: mime === "image/png" ? SaveFormat.PNG : SaveFormat.JPEG,
        compress: mime === "image/png" ? 1 : quality, base64: true });
      try {
        if (!saved.base64 || !cached(saved.uri)) throw new PhoneImageError("unreadable");
        const bytes = imageByteCount(saved.base64);
        if (bytes > PHONE_IMAGE_LIMITS.imageBytes) continue;
        // Check actual encoded signatures, not a provider's filename/MIME.
        if (mime === "image/png" ? !saved.base64.startsWith("iVBORw0KGgo") : !saved.base64.startsWith("/9j/")) throw new PhoneImageError("unreadable");
        const [attachment] = phoneImages([{ type: "image", name: photoName(asset.fileName, mime), media_type: mime, data_base64: saved.base64 }]);
        return { id: randomUUID(), bytes, attachment };
      } finally { removeCopy(saved.uri); }
    }
    throw new PhoneImageError("tooLarge");
  } finally { rendered?.release(); context?.release(); if (removeSource) removeCopy(asset.uri); }
}
