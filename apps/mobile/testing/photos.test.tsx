import { afterEach, describe, expect, it, vi } from "vitest";
const sdk = vi.hoisted(() => ({ pick: vi.fn(), pending: vi.fn(), save: vi.fn(), resize: vi.fn(), release: vi.fn(), copy: vi.fn(), deleted: [] as string[], width: 2048, height: 1536, size: 1024, copySize: 1024 }));
vi.mock("expo-crypto", () => ({ randomUUID: () => "picked-photo" }));
vi.mock("expo-image-picker", () => ({ launchImageLibraryAsync: sdk.pick, getPendingResultAsync: sdk.pending }));
vi.mock("expo-file-system", () => ({ Paths: { cache: { uri: "file:///cache/" } }, File: class {
  uri: string;
  constructor(uri: string | { uri: string }, name?: string) { this.uri = typeof uri === "string" ? uri : uri.uri + (name ?? ""); }
  get size() { return this.uri.startsWith("content:") ? sdk.size : sdk.copySize; }
  copy(destination: { uri: string }) { return sdk.copy(this.uri, destination.uri); }
  delete() { sdk.deleted.push(this.uri); }
} }));
vi.mock("expo-image-manipulator", () => ({ SaveFormat: { PNG: "png", JPEG: "jpeg" }, ImageManipulator: { manipulate: () => ({
  resize: sdk.resize, release: sdk.release, renderAsync: async () => ({ width: sdk.width, height: sdk.height, release: sdk.release, saveAsync: sdk.save }),
}) } }));
import { importSharedPhoto, selectPhoto, recoverPhoto } from "../src/client/photos";
import { Image } from "./nativeFixture";
import { PhoneImageError } from "../../../packages/phone-client/images";
const asset = { uri: "file:///cache/ImagePicker/input.png", type: "image", width: 4000, height: 3000, mimeType: "image/png", fileSize: 99_000_000, fileName: "folder/图片.png" };
const png = { uri: "file:///cache/ImageManipulator/result.png", base64: "iVBORw0KGgo=" };
afterEach(() => { vi.restoreAllMocks(); vi.clearAllMocks(); sdk.deleted.length = 0; sdk.width = 2048; sdk.height = 1536; sdk.size = 1024; sdk.copySize = 1024; });
describe("native photo SDK binding (no pixels or physical picker)", () => {
  it("normalizes a single Android fallback without opening a selector", async () => {
    sdk.pending.mockResolvedValue({ canceled: false, assets: [asset] }); sdk.save.mockResolvedValue(png);
    expect((await recoverPhoto())?.attachment.name).toBe("图片.png"); expect(sdk.pick).not.toHaveBeenCalled();
    expect(sdk.deleted).toEqual([png.uri, asset.uri]);
  });
  it("keeps null/cancelled results separate from unreadable or multiple SDK results", async () => {
    for (const result of [null, { canceled: true }]) { sdk.pending.mockResolvedValue(result); await expect(recoverPhoto()).resolves.toBeUndefined(); }
    for (const result of [{ code: "E_PICKER", message: "provider/private/path" }, { canceled: false, assets: [] }, { canceled: false, assets: [asset, asset] }]) {
      sdk.pending.mockResolvedValue(result); await expect(recoverPhoto()).rejects.toMatchObject({ reason: "unreadable" });
    }
    expect(sdk.save).not.toHaveBeenCalled(); expect(sdk.pick).not.toHaveBeenCalled();
  });
  it("copies a granted share URI and deletes only its own copies after normalization", async () => {
    sdk.copy.mockResolvedValue(undefined); sdk.save.mockResolvedValue(png);
    const photo = await importSharedPhoto("content://photos/original/one", "image/png", 1);
    expect(photo.attachment.name).toBe("shared-photo-2.png"); expect(sdk.pick).not.toHaveBeenCalled();
    expect(sdk.copy).toHaveBeenCalledExactlyOnceWith("content://photos/original/one", "file:///cache/SynchordShare-picked-photo.png");
    expect(sdk.deleted).toEqual([png.uri, "file:///cache/SynchordShare-picked-photo.png"]); expect(sdk.deleted).not.toContain("content://photos/original/one");
  });
  it("refuses remote/private paths, excessive or unknown provider input before decoding", async () => {
    for (const uri of ["https://example.com/a.png", "file:///user/original.png", "file:///cache/private.json", "content://user:password@photos/one"]) await expect(importSharedPhoto(uri, "image/png", 0)).rejects.toBeInstanceOf(PhoneImageError);
    sdk.size = 0; await expect(importSharedPhoto("content://photos/one", "image/png", 0)).rejects.toMatchObject({ reason: "unreadable" });
    sdk.size = 32 * 1024 * 1024 + 1; await expect(importSharedPhoto("content://photos/one", "image/png", 0)).rejects.toMatchObject({ reason: "tooLarge" });
    expect(sdk.copy).not.toHaveBeenCalled(); expect(sdk.save).not.toHaveBeenCalled(); expect(sdk.deleted).toEqual([]);
  });
  it("rechecks actual copied bytes and dimensions, and cleans up after provider/decode errors", async () => {
    sdk.copy.mockResolvedValue(undefined); sdk.copySize = 32 * 1024 * 1024 + 1;
    await expect(importSharedPhoto("content://photos/one", "image/png", 0)).rejects.toMatchObject({ reason: "tooLarge" }); expect(sdk.save).not.toHaveBeenCalled();
    sdk.copySize = 1024; vi.spyOn(Image, "getSize").mockImplementation((_uri, success) => success(20000, 20000));
    await expect(importSharedPhoto("content://photos/one", "image/png", 0)).rejects.toMatchObject({ reason: "tooLarge" });
    sdk.copy.mockRejectedValue(new Error("Provider failed")); await expect(importSharedPhoto("content://photos/one", "image/png", 0)).rejects.toThrow("Provider failed");
    expect(sdk.deleted).toHaveLength(3); expect(sdk.deleted.every((uri) => uri === "file:///cache/SynchordShare-picked-photo.png")).toBe(true);
  });
  it("requests only one image and normalizes bounded pixels without trusting provider file size", async () => {
    sdk.pick.mockResolvedValue({ canceled: false, assets: [asset] }); sdk.save.mockResolvedValue(png);
    const photo = await selectPhoto();
    expect(sdk.pick).toHaveBeenCalledExactlyOnceWith({ mediaTypes: ["images"], allowsMultipleSelection: false, allowsEditing: false, quality: 1, base64: false, exif: false, legacy: false });
    expect(sdk.resize).toHaveBeenCalledWith({ width: 2048, height: 1536 });
    expect(photo).toEqual({ id: "picked-photo", bytes: 8, attachment: { type: "image", name: "图片.png", media_type: "image/png", data_base64: png.base64 } });
    expect(sdk.deleted).toEqual([png.uri, asset.uri]); expect(sdk.release).toHaveBeenCalledTimes(2);
  });
  it("returns nothing on cancellation and never launches another selection concurrently", async () => {
    let resolve!: (value: unknown) => void; sdk.pick.mockReturnValue(new Promise((done) => { resolve = done; }));
    const first = selectPhoto(); await expect(selectPhoto()).rejects.toThrow(/selection/); resolve({ canceled: true, assets: null });
    await expect(first).resolves.toBeUndefined(); expect(sdk.save).not.toHaveBeenCalled(); expect(sdk.deleted).toEqual([]);
  });
  it("uses encoded JPEG bytes for other formats and cleans only its own cache copies", async () => {
    sdk.pick.mockResolvedValue({ canceled: false, assets: [{ ...asset, mimeType: "image/heic", fileName: "image.heic" }] });
    sdk.save.mockResolvedValue({ uri: "file:///cache/ImageManipulator/result.jpg", base64: "/9j/AA==" });
    const photo = await selectPhoto(); expect(photo?.attachment.name).toBe("image.jpg"); expect(photo?.attachment.media_type).toBe("image/jpeg");
    expect(sdk.save).toHaveBeenCalledWith({ format: "jpeg", compress: 0.85, base64: true });
    sdk.pick.mockResolvedValue({ canceled: false, assets: [{ ...asset, uri: "file:///user/original.png" }] });
    await expect(selectPhoto()).rejects.toBeInstanceOf(PhoneImageError); expect(sdk.deleted).not.toContain("file:///user/original.png");
  });
  it("bounds PNG fallback resizing and reports oversized output without leaving its generated copies", async () => {
    sdk.pick.mockResolvedValue({ canceled: false, assets: [asset] }); sdk.save.mockResolvedValue({ ...png, base64: "A".repeat(Math.ceil((4 * 1024 * 1024 + 1) / 3) * 4) });
    await expect(selectPhoto()).rejects.toMatchObject({ reason: "tooLarge" });
    expect(sdk.save).toHaveBeenCalledTimes(3); expect(sdk.resize).toHaveBeenCalledWith({ width: 1024, height: 768 });
    expect(sdk.resize).toHaveBeenCalledWith({ width: 512, height: 384 }); expect(sdk.deleted.filter((uri) => uri === png.uri)).toHaveLength(3);
    expect(sdk.deleted.at(-1)).toBe(asset.uri);
  });
  it("refuses mismatched encoded data and releases copies after save/decode failure", async () => {
    sdk.pick.mockResolvedValue({ canceled: false, assets: [asset] }); sdk.save.mockResolvedValue({ ...png, base64: "/9j/AA==" });
    await expect(selectPhoto()).rejects.toMatchObject({ reason: "unreadable" }); expect(sdk.deleted).toEqual([png.uri, asset.uri]);
    sdk.save.mockRejectedValue(new Error("Decoder failed")); await expect(selectPhoto()).rejects.toThrow("Decoder failed");
    expect(sdk.deleted.at(-1)).toBe(asset.uri);
  });
});
