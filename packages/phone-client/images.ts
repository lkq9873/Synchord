import { PHONE_IMAGE_LIMITS, type PhoneImageAttachment } from "../../apps/desktop/src/phoneContract";

export class PhoneImageError extends Error {
  constructor(readonly reason: "unreadable" | "tooLarge" | "count" | "total") { super(reason); this.name = "PhoneImageError"; }
}
function refuse(reason: PhoneImageError["reason"]): never { throw new PhoneImageError(reason); }
function bytes(text: string): number {
  let size = 0;
  for (const character of text) {
    const code = character.codePointAt(0)!;
    size += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  return size;
}
export function imageByteCount(data: string): number {
  if (typeof data !== "string" || !data || data.length % 4 || !/^[A-Za-z0-9+/]*={0,2}$/.test(data)) refuse("unreadable");
  return data.length / 4 * 3 - (data.endsWith("==") ? 2 : data.endsWith("=") ? 1 : 0);
}

/** Match the shipped gateway limits, without Buffer or a browser decoder. */
export function phoneImages(images: readonly PhoneImageAttachment[]): PhoneImageAttachment[] {
  if (!Array.isArray(images) || images.length > PHONE_IMAGE_LIMITS.count) refuse("count");
  let total = 0;
  return images.map((image) => {
    if (!image || image.type !== "image" || Object.keys(image).some((key) => !["type", "name", "media_type", "data_base64"].includes(key))
      || typeof image.name !== "string" || !image.name || bytes(image.name) > 255 || /[\p{Cc}\p{Cs}\\/]/u.test(image.name)
      || !(PHONE_IMAGE_LIMITS.types as readonly string[]).includes(image.media_type)) refuse("unreadable");
    if (typeof image.data_base64 !== "string" || image.data_base64.length > Math.ceil(PHONE_IMAGE_LIMITS.imageBytes / 3) * 4) refuse("tooLarge");
    const size = imageByteCount(image.data_base64);
    if (size > PHONE_IMAGE_LIMITS.imageBytes) refuse("tooLarge");
    total += size;
    if (total > PHONE_IMAGE_LIMITS.totalBytes) refuse("total");
    return { type: "image", name: image.name, media_type: image.media_type, data_base64: image.data_base64 };
  });
}

/** Names reflect the encoded pixels, not a picker/provider's original MIME. */
export function photoName(original: string | null | undefined, mime: "image/png" | "image/jpeg"): string {
  const extension = mime === "image/png" ? ".png" : ".jpg";
  const stem = (original?.split(/[\\/]/).at(-1) ?? "photo").replace(/[\p{Cc}\p{Cs}]/gu, "").replace(/\.[^.]*$/, "").trim() || "photo";
  let name = "", length = 0;
  for (const character of stem) {
    length += bytes(character);
    if (length > 255 - extension.length) break;
    name += character;
  }
  return `${name || "photo"}${extension}`;
}
