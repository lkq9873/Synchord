import { describe, expect, it } from "vitest";

import { chooseAllRows, chooseRows, HISTORY_BATCH_LIMIT } from "./historySelection";

const rows = ["a", "b", "c", "d", "e"];
const keyOf = (row: string) => row;
const keys = (chosen: ReadonlyMap<string, string> | undefined) => chosen ? [...chosen.keys()] : undefined;

describe("choosing several History rows", () => {
  it("takes and leaves one row a click, and a run on a Shift-click from the row clicked before", () => {
    let chosen = chooseRows(new Map(), rows, keyOf, "b", undefined, false)!;
    expect(keys(chosen)).toEqual(["b"]);
    chosen = chooseRows(chosen, rows, keyOf, "d", "b", true)!;
    expect(keys(chosen)?.sort()).toEqual(["b", "c", "d"]);
    // A run upwards, and a plain click that leaves one.
    chosen = chooseRows(chosen, rows, keyOf, "a", "d", true)!;
    expect(keys(chosen)?.sort()).toEqual(["a", "b", "c", "d"]);
    expect(keys(chooseRows(chosen, rows, keyOf, "c", "a", false))?.sort()).toEqual(["a", "b", "d"]);
    // Shift with nothing clicked before takes the one row.
    expect(keys(chooseRows(new Map(), rows, keyOf, "e", undefined, true))).toEqual(["e"]);
  });

  it("refuses a choice past the service's batch limit whole, and selects at most that many at once", () => {
    const many = Array.from({ length: HISTORY_BATCH_LIMIT + 5 }, (_, index) => `row-${index}`);
    const all = chooseAllRows(many, keyOf);
    expect(all.size).toBe(HISTORY_BATCH_LIMIT);
    expect(chooseRows(all, many, keyOf, `row-${HISTORY_BATCH_LIMIT + 1}`, undefined, false)).toBeUndefined();
    expect(chooseRows(new Map(), many, keyOf, many.at(-1)!, many[0], true)).toBeUndefined();
  });
});
