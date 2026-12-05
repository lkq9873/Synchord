import { describe, expect, it } from "vitest";
import { phoneImages, photoName, PhoneImageError } from "../../../../../packages/phone-client/images";
import { imageAttachments } from "./conversations";
import { PHONE_IMAGE_LIMITS } from "../../../src/phoneContract";
const photo = { type: "image" as const, name: "screen.png", media_type: "image/png", data_base64: "iVBORw0KGgo=" };
describe("native images agree with the shipped gateway", () => {
  it("keeps portable images only, copied independently of the draft, within the same gateway limits", () => {
    const result = phoneImages([photo]); expect(result).toEqual(imageAttachments([photo])); expect(result[0]).not.toBe(photo);
    expect(() => phoneImages(Array(9).fill(photo))).toThrow(PhoneImageError);
    const full = { ...photo, data_base64: Buffer.alloc(PHONE_IMAGE_LIMITS.imageBytes).toString("base64") };
    expect(phoneImages([full, full])).toEqual(imageAttachments([full, full]));
    expect(() => phoneImages([full, full, photo])).toThrow(PhoneImageError);
  });
  it.each([{ name: "folder/image.png" }, { name: "x".repeat(256) }, { name: "界".repeat(86) }, { name: "\ud800" }, { name: "bad\n" }, { media_type: "image/svg+xml" }, { data_base64: "" }, { data_base64: "!!!=" }, { data_base64: "AA" }, { type: "workspace_file", path: "/private" }])("refuses input the gateway cannot admit (%s)", (change) => {
    const value = [{ ...photo, ...change }] as typeof photo[];
    expect(() => phoneImages(value)).toThrow(PhoneImageError); expect(() => imageAttachments(value)).toThrow();
  });
  it("normalizes provider filenames by UTF-8 bytes, preserving full characters and actual encoded extension", () => {
    for (const name of ["folder/screen.heic", "界".repeat(500) + ".png", "🤖".repeat(500) + ".jpg", "/\ud800\n.jpg", null]) {
      const result = { ...photo, name: photoName(name, "image/jpeg"), media_type: "image/jpeg" };
      expect(Buffer.byteLength(result.name)).toBeLessThanOrEqual(255); expect(result.name.endsWith(".jpg")).toBe(true);
      expect(imageAttachments(phoneImages([result]))).toEqual([result]);
    }
  });
});
