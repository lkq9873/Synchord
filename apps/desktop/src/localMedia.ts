export type RasterMime = "image/png" | "image/jpeg" | "image/webp";

export interface LocalImage {
  mimeType: RasterMime;
  width: number;
  height: number;
  dataUrl: string;
}

function bytes(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

export function rasterMime(header: Uint8Array): RasterMime | undefined {
  if (header.length >= 8 && header[0] === 0x89 && header[1] === 0x50 && header[2] === 0x4e && header[3] === 0x47) return "image/png";
  if (header.length >= 3 && header[0] === 0xff && header[1] === 0xd8 && header[2] === 0xff) return "image/jpeg";
  if (
    header.length >= 12
    && header[0] === 0x52 && header[1] === 0x49 && header[2] === 0x46 && header[3] === 0x46
    && header[8] === 0x57 && header[9] === 0x45 && header[10] === 0x42 && header[11] === 0x50
  ) return "image/webp";
  return undefined;
}

export async function readLocalRasterFile(
  file: File,
  limits: { maxBytes: number; maxWidth: number; maxHeight: number },
): Promise<LocalImage | undefined> {
  if (file.size <= 0 || file.size > limits.maxBytes) return undefined;
  const buffer = new Uint8Array(await file.arrayBuffer());
  const mimeType = rasterMime(buffer);
  if (!mimeType) return undefined;
  const dataUrl = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
  if (!dataUrl.startsWith(`data:${mimeType};base64,`) || bytes(dataUrl) > limits.maxBytes * 2) return undefined;
  const image = await decodeImage(dataUrl);
  if (!image || image.width < 1 || image.height < 1 || image.width > limits.maxWidth || image.height > limits.maxHeight) return undefined;
  return { mimeType, width: image.width, height: image.height, dataUrl };
}

export function decodeImage(dataUrl: string): Promise<{ width: number; height: number } | undefined> {
  return new Promise((resolve) => {
    const image = new Image();
    image.onload = () => resolve({ width: image.naturalWidth, height: image.naturalHeight });
    image.onerror = () => resolve(undefined);
    image.src = dataUrl;
  });
}

function canvasBlob(canvas: HTMLCanvasElement, mimeType: RasterMime, quality?: number): Promise<Blob | undefined> {
  return new Promise((resolve) => canvas.toBlob((blob) => resolve(blob ?? undefined), mimeType, quality));
}

async function blobImage(blob: Blob): Promise<LocalImage | undefined> {
  const dataUrl = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
  const mimeType = rasterMime(new Uint8Array(await blob.arrayBuffer()));
  const dimensions = mimeType ? await decodeImage(dataUrl) : undefined;
  return mimeType && dimensions ? { mimeType, ...dimensions, dataUrl } : undefined;
}

export async function fitLocalRasterFile(
  file: File,
  limits: { maxSourceBytes: number; maxWidth: number; maxHeight: number; maxOutputBytes: number },
): Promise<LocalImage | undefined> {
  const source = await readLocalRasterFile(file, { maxBytes: limits.maxSourceBytes, maxWidth: 8192, maxHeight: 8192 });
  if (!source) return undefined;
  const scale = Math.min(1, limits.maxWidth / source.width, limits.maxHeight / source.height);
  const width = Math.max(1, Math.round(source.width * scale));
  const height = Math.max(1, Math.round(source.height * scale));
  const image = new Image();
  image.src = source.dataUrl;
  if (!image.complete) await new Promise<void>((resolve, reject) => { image.onload = () => resolve(); image.onerror = () => reject(new Error("image decode failed")); });
  const canvas = document.createElement("canvas");
  canvas.width = width; canvas.height = height;
  canvas.getContext("2d")?.drawImage(image, 0, 0, width, height);
  for (const quality of [0.9, 0.82, 0.72, 0.62]) {
    const blob = await canvasBlob(canvas, "image/webp", quality);
    if (blob && blob.size <= limits.maxOutputBytes) return blobImage(blob);
  }
  return undefined;
}

/**
 * Crop a region of `source` and re-encode it.
 *
 * `aspect` is width over height. Avatars pass 1; a background passes the shape
 * of the window it will fill, because the workbench paints it with
 * `background-size: cover` and `background-position: center` -- so without a
 * crop the only part a wide window can show of a tall image is the middle
 * band, whatever the interesting part of the picture is.
 */
/**
 * The source-pixel rectangle a crop keeps, given the shape it must have.
 *
 * The preview and the encoder both need this, and a preview that computes it
 * even slightly differently from the encoder shows the user a region they do
 * not get -- so there is one implementation and both call it.
 */
export function cropRegion(
  source: { width: number; height: number },
  crop: { x: number; y: number; zoom: number; aspect?: number },
): { sx: number; sy: number; width: number; height: number } {
  const aspect = Math.max(0.1, Math.min(10, crop.aspect ?? 1));
  const zoom = Math.max(1, crop.zoom);
  // The largest box of this shape that fits the source, then divided by zoom.
  const width = Math.min(source.width, source.height * aspect) / zoom;
  const height = width / aspect;
  return {
    sx: Math.max(0, (source.width - width) * Math.max(0, Math.min(1, crop.x))),
    sy: Math.max(0, (source.height - height) * Math.max(0, Math.min(1, crop.y))),
    width,
    height,
  };
}

export async function cropImageRegion(
  source: LocalImage,
  crop: { x: number; y: number; zoom: number; aspect?: number },
  output: { width: number; height: number; maxOutputBytes?: number },
): Promise<LocalImage | undefined> {
  const image = new Image();
  image.src = source.dataUrl;
  if (!image.complete) await new Promise<void>((resolve, reject) => { image.onload = () => resolve(); image.onerror = () => reject(new Error("image decode failed")); });
  const { sx, sy, width, height } = cropRegion(source, crop);
  const canvas = document.createElement("canvas");
  canvas.width = output.width; canvas.height = output.height;
  canvas.getContext("2d")?.drawImage(image, sx, sy, width, height, 0, 0, output.width, output.height);
  // Same quality ladder as fitLocalRasterFile: a crop large enough to be worth
  // keeping can outgrow the store it is about to be written to, and a write
  // that silently fails its size check looks to the user like nothing happened.
  const budget = output.maxOutputBytes ?? Number.POSITIVE_INFINITY;
  for (const quality of [0.9, 0.82, 0.72, 0.62]) {
    const blob = await canvasBlob(canvas, "image/webp", quality);
    if (blob && blob.size <= budget) return blobImage(blob);
  }
  return undefined;
}
