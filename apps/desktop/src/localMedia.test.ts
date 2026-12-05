import { describe, expect, it } from "vitest";

import { cropRegion, rasterMime } from "./localMedia";

describe("local raster copies", () => {
  it("accepts PNG JPEG and WebP headers and rejects SVG", () => {
    expect(rasterMime(Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a))).toBe("image/png");
    expect(rasterMime(Uint8Array.of(0xff, 0xd8, 0xff, 0xe0))).toBe("image/jpeg");
    const webp = new Uint8Array(12);
    webp.set([0x52, 0x49, 0x46, 0x46, 0, 0, 0, 0, 0x57, 0x45, 0x42, 0x50]);
    expect(rasterMime(webp)).toBe("image/webp");
    expect(rasterMime(new TextEncoder().encode("<svg xmlns='http://www.w3.org/2000/svg'></svg>"))).toBeUndefined();
  });
});

describe("crop regions", () => {
  it("keeps the whole of a square source at zoom 1 and aspect 1", () => {
    expect(cropRegion({ width: 900, height: 900 }, { x: 0.5, y: 0.5, zoom: 1 })).toEqual({ sx: 0, sy: 0, width: 900, height: 900 });
  });

  it("takes a band of the asked-for shape out of a taller source", () => {
    // A near-square picture in a 16:9 window: this is the case the workbench's
    // `cover` used to decide alone, always in favour of the middle.
    const region = cropRegion({ width: 1600, height: 1600 }, { x: 0.5, y: 0, zoom: 1, aspect: 16 / 9 });
    expect(region.width).toBe(1600);
    expect(Math.round(region.height)).toBe(900);
    expect(region.sx).toBe(0);
    expect(region.sy).toBe(0);
  });

  it("moves the band to the part of the picture the user picked", () => {
    const top = cropRegion({ width: 1600, height: 1600 }, { x: 0.5, y: 0, zoom: 1, aspect: 16 / 9 });
    const bottom = cropRegion({ width: 1600, height: 1600 }, { x: 0.5, y: 1, zoom: 1, aspect: 16 / 9 });
    expect(Math.round(bottom.sy)).toBe(700);
    expect(bottom.sy).toBeGreaterThan(top.sy);
    expect(bottom.height).toBe(top.height);
  });

  it("stays inside the source whichever axis the shape runs out of first", () => {
    // Both orientations on purpose: a region sized from the width alone still
    // fits a source that is wider than the shape it is being cropped to, so a
    // square-ish source proves nothing. 1920x400 into a square is the case
    // where forgetting the other axis overflows the picture.
    const sources = [{ width: 1200, height: 800 }, { width: 1920, height: 400 }, { width: 400, height: 1920 }];
    const crops = [{ x: -3, y: 4, zoom: 0 }, { x: 2, y: -1, zoom: -5 }, { x: 0.5, y: 0.5, zoom: 3 }, { x: 0, y: 0, zoom: 1 }];
    for (const source of sources) {
      for (const crop of crops) {
        for (const aspect of [0.5, 1, 2]) {
          const region = cropRegion(source, { ...crop, aspect });
          expect(region.sx).toBeGreaterThanOrEqual(0);
          expect(region.sy).toBeGreaterThanOrEqual(0);
          expect(region.sx + region.width).toBeLessThanOrEqual(source.width + 1e-9);
          expect(region.sy + region.height).toBeLessThanOrEqual(source.height + 1e-9);
        }
      }
    }
  });

  it("gives the region the aspect that was asked for", () => {
    for (const aspect of [0.5, 1, 16 / 9, 3]) {
      const region = cropRegion({ width: 1920, height: 1200 }, { x: 0.3, y: 0.7, zoom: 1.4, aspect });
      expect(region.width / region.height).toBeCloseTo(aspect, 6);
    }
  });
});
