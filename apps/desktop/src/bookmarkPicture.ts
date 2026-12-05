import { readLocalRasterFile } from "./localMedia";
import { PICTURE_MAX_BYTES } from "./webBookmarks";

/** The side a bookmark's picture is kept at: twice the tile's mark, for a sharp one. */
const SIDE = 64;

/**
 * A picture chosen for a bookmark, as it is kept: its middle square drawn at
 * 64 px, a PNG (or WebP, where that is smaller than the limit and PNG is not).
 * `undefined` for a file that is no PNG, JPEG or WebP, or that cannot be made
 * small enough.
 */
export async function bookmarkPicture(file: File): Promise<string | undefined> {
  const image = await readLocalRasterFile(file, { maxBytes: 8 * 1024 * 1024, maxWidth: 8192, maxHeight: 8192 }).catch(() => undefined);
  if (!image) return undefined;
  const drawn = await draw(image.dataUrl).catch(() => undefined);
  const fits = (dataUrl: string | undefined) => dataUrl !== undefined && dataUrl.length <= PICTURE_MAX_BYTES;
  if (drawn) return drawn.find(fits);
  // Nothing to draw with (a page without a canvas): a picture already small enough is kept as it is.
  return fits(image.dataUrl) ? image.dataUrl : undefined;
}

async function draw(source: string): Promise<string[] | undefined> {
  const canvas = document.createElement("canvas");
  canvas.width = SIDE;
  canvas.height = SIDE;
  const context = canvas.getContext("2d");
  if (!context) return undefined;
  const image = new Image();
  image.src = source;
  await image.decode();
  const side = Math.min(image.naturalWidth, image.naturalHeight);
  if (side <= 0) return undefined;
  context.imageSmoothingQuality = "high";
  context.drawImage(image, (image.naturalWidth - side) / 2, (image.naturalHeight - side) / 2, side, side, 0, 0, SIDE, SIDE);
  return [canvas.toDataURL("image/png"), canvas.toDataURL("image/webp", 0.9)].filter((dataUrl) => /^data:image\/(png|webp);base64,/.test(dataUrl));
}
