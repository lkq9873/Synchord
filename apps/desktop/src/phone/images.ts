import { PHONE_IMAGE_LIMITS, type PhoneImageAttachment } from "../phoneContract";

/**
 * Photos for a turn sent from the phone, within the desktop's limits
 * (`PHONE_IMAGE_LIMITS`, which the gateway checks again). A photo is sent as
 * it is when it already fits -- a screenshot stays a sharp PNG -- and is
 * otherwise drawn again at most `LONGEST_SIDE` across as a JPEG: a camera's
 * 12 MP picture is far more than a model looks at, and a phone's uplink
 * pays for every byte.
 */
export const LONGEST_SIDE = 2048;

export interface PickedImage {
  id: string;
  name: string;
  /** A preview for the composer; revoked when the image is dropped or sent. */
  url: string;
  bytes: number;
  attachment: PhoneImageAttachment;
}

/** Why a photo cannot go: the phone says it in its own words. */
export class ImageRefused extends Error {
  constructor(readonly reason: "unreadable" | "tooLarge") { super(reason); }
}

interface Drawn { width: number; height: number; draw(context: CanvasRenderingContext2D, width: number, height: number): void; close?(): void }

async function decode(file: Blob): Promise<Drawn> {
  if (typeof createImageBitmap === "function") {
    try {
      const bitmap = await createImageBitmap(file);
      return { width: bitmap.width, height: bitmap.height, draw: (context, width, height) => context.drawImage(bitmap, 0, 0, width, height), close: () => bitmap.close() };
    } catch { /* an older Safari: through an <img> below */ }
  }
  const url = URL.createObjectURL(file);
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    return { width: image.naturalWidth, height: image.naturalHeight, draw: (context, width, height) => context.drawImage(image, 0, 0, width, height) };
  } finally {
    URL.revokeObjectURL(url);
  }
}

function base64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).replace(/^data:[^,]*,/, ""));
    reader.onerror = () => reject(reader.error ?? new Error("The photo could not be read."));
    reader.readAsDataURL(blob);
  });
}

/** The size a picture is drawn at so its longer side is at most `LONGEST_SIDE`. */
export function fitted(width: number, height: number): { width: number; height: number } {
  const scale = Math.min(1, LONGEST_SIDE / Math.max(width, height));
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

/** A name the computer takes: the file's own, without folders, ending as its type does. */
export function imageName(name: string, type: string): string {
  const base = (name.split(/[\\/]/).at(-1) || "photo").replace(/[\p{Cc}\p{Cs}]/gu, "").slice(0, 200) || "photo";
  if (type !== "image/jpeg") return base;
  return /\.(jpe?g)$/i.test(base) ? base : `${base.replace(/\.[^.]*$/, "") || "photo"}.jpg`;
}

async function reencoded(file: Blob, picture: Drawn): Promise<Blob> {
  const size = fitted(picture.width, picture.height);
  const canvas = document.createElement("canvas");
  canvas.width = size.width;
  canvas.height = size.height;
  const context = canvas.getContext("2d");
  if (!context) throw new ImageRefused("unreadable");
  // A transparent picture becomes a JPEG on white, as it would print.
  context.fillStyle = "#fff";
  context.fillRect(0, 0, size.width, size.height);
  picture.draw(context, size.width, size.height);
  for (const quality of [0.85, 0.7, 0.55]) {
    const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
    if (blob && blob.size <= PHONE_IMAGE_LIMITS.imageBytes) return blob;
  }
  throw new ImageRefused("tooLarge");
}

/** One picked photo, ready to go with a turn. */
export async function imageForTurn(file: File, id: string): Promise<PickedImage> {
  const allowed = (PHONE_IMAGE_LIMITS.types as readonly string[]).includes(file.type);
  let blob: Blob = file;
  let type = file.type;
  // An animation keeps its frames when it fits; it cannot be drawn smaller.
  if (!(allowed && file.type === "image/gif" && file.size <= PHONE_IMAGE_LIMITS.imageBytes)) {
    const picture = await decode(file).catch(() => { throw new ImageRefused("unreadable"); });
    try {
      const small = picture.width <= LONGEST_SIDE && picture.height <= LONGEST_SIDE;
      if (!(allowed && small && file.size <= PHONE_IMAGE_LIMITS.imageBytes)) {
        blob = await reencoded(file, picture);
        type = "image/jpeg";
      }
    } finally {
      picture.close?.();
    }
  }
  const data = await base64(blob);
  return {
    id, name: imageName(file.name, type), url: URL.createObjectURL(blob), bytes: blob.size,
    attachment: { type: "image", name: imageName(file.name, type), media_type: type, data_base64: data },
  };
}

/** Whether `more` can join `picked` within the count and the total. */
export function roomFor(picked: PickedImage[], more: PickedImage[]): "count" | "total" | undefined {
  if (picked.length + more.length > PHONE_IMAGE_LIMITS.count) return "count";
  const total = [...picked, ...more].reduce((sum, image) => sum + image.bytes, 0);
  return total > PHONE_IMAGE_LIMITS.totalBytes ? "total" : undefined;
}
