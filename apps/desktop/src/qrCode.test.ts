import { describe, expect, it } from "vitest";

import { qrCode, qrPath, qrVersionFor } from "./qrCode";

const picture = (rows: boolean[][]) => rows.map((row) => row.map((dark) => (dark ? "#" : ".")).join(""));

/** The 15 format bits around the top-left finder, most significant first, unmasked. */
function formatBits(matrix: boolean[][]): number {
  const at = (row: number, column: number) => (matrix[row][column] ? 1 : 0);
  const cells: Array<[number, number]> = [
    [8, 0], [8, 1], [8, 2], [8, 3], [8, 4], [8, 5], [8, 7], [8, 8], [7, 8],
    [5, 8], [4, 8], [3, 8], [2, 8], [1, 8], [0, 8],
  ];
  return cells.reduce((bits, [row, column]) => (bits << 1) | at(row, column), 0) ^ 0x5412;
}

describe("the pairing link's QR code", () => {
  // Read back by ZXing (zxing-cpp) when it was written, as were all ten
  // versions at their capacity edges and a symbol with a 4x4 smudge; this
  // keeps the encoder from changing what it draws unnoticed.
  it("draws the pairing link as it was verified", () => {
    expect(picture(qrCode("https://pc.tail1234.ts.net/phone/#pair=K7QM2X9TR4WD"))).toEqual([
      "#######....##...#..##..#..#######",
      "#.....#..#.....#..#..#....#.....#",
      "#.###.#.#.#.#.##....##..#.#.###.#",
      "#.###.#.#.#.#.....#.......#.###.#",
      "#.###.#.##..#####...#.#...#.###.#",
      "#.....#.#....##..###.#..#.#.....#",
      "#######.#.#.#.#.#.#.#.#.#.#######",
      "........#####.#.#..######........",
      "#.#####..######..####.#.#.#####..",
      "#.##.#...#..##..#####..#..##.##.#",
      ".....##...##.###.#...#..###.#.#..",
      "#..###.####.##.#.######..#..#####",
      "#.#.###.#.##..###..#.##..#..##.##",
      ".##..#..##..#..#.##...###..#..###",
      "#.....####.##..###...##..#####.#.",
      "....##...##.####..#.##...###.##..",
      "#.##.##.###..#####.....#.#.###..#",
      ".#...#.....#.##.#.##.###.###.##.#",
      ".###########.#.##.#..##.#.###.#..",
      ".##.##....###...#...##.#.#######.",
      "##.#..###..##.....#..####...##.#.",
      "##.##......##.####..###..##...#.#",
      "#.##.##..##......#..##........##.",
      "#..#......#####.#.#####.#..######",
      "#.###.###...###..#..#...#####....",
      "........#..#.#...###.##.#...#.#.#",
      "#######..##.####.#..#..##.#.#.##.",
      "#.....#.###.#.######.#..#...###.#",
      "#.###.#.#..#.####...#...######.##",
      "#.###.#.#.#.#.##..#.####.#..#.###",
      "#.###.#.#.#....##.......#.##.##..",
      "#.....#....##..#....##.###..###..",
      "#######.###...####..#..#####...#.",
    ]);
  });

  it("takes the smallest version that holds the text, up to version 10", () => {
    expect([1, 14, 15, 26, 27, 62, 63, 106, 107, 213].map(qrVersionFor)).toEqual([1, 1, 2, 2, 3, 4, 5, 6, 7, 10]);
    expect(qrVersionFor(214)).toBeUndefined();
    expect(() => qrCode("x".repeat(214))).toThrow(/214 bytes/);
    // Bytes, not characters: each of these is three in UTF-8.
    expect(qrCode("配".repeat(5))).toHaveLength(25);
  });

  it("says level M and its mask in format bits that check, twice", () => {
    for (const text of ["a", "https://pc.tail1234.ts.net/phone/#pair=K7QM2X9TR4WD", "y".repeat(180)]) {
      const matrix = qrCode(text);
      const size = matrix.length;
      const format = formatBits(matrix);
      expect(format >>> 13, "level M").toBe(0);
      let remainder = format >>> 10;
      for (let i = 0; i < 10; i++) remainder = (remainder << 1) ^ ((remainder >>> 9) * 0x537);
      expect(remainder & 0x3ff, "BCH check").toBe(format & 0x3ff);
      // The second copy: below the top-right finder and beside the bottom-left one.
      const second = [
        ...Array.from({ length: 7 }, (_, i) => matrix[size - 1 - i][8]),
        ...Array.from({ length: 8 }, (_, i) => matrix[8][size - 8 + i]),
      ].reduce((bits, dark) => (bits << 1) | (dark ? 1 : 0), 0) ^ 0x5412;
      expect(second).toBe(format);
      expect(matrix[size - 8][8], "the dark module").toBe(true);
    }
  });

  it("carries its version from version 7 on", () => {
    const matrix = qrCode("v".repeat(120));
    expect(matrix).toHaveLength(45);
    // Bottom left, six columns of three: version 7 is 000111 110010 010100.
    let bits = 0;
    for (let i = 17; i >= 0; i--) bits = (bits << 1) | (matrix[45 - 11 + (i % 3)][Math.floor(i / 3)] ? 1 : 0);
    expect(bits).toBe(0x07c94);
  });

  it("draws the dark modules as one path inside a quiet zone", () => {
    const matrix = [[true, false], [false, true]];
    expect(qrPath(matrix)).toBe("M4 4h1v1h-1zM5 5h1v1h-1z");
  });
});
