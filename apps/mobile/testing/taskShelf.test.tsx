import { describe, expect, it, vi } from "vitest";
import { readTaskShelf, TaskShelf } from "../src/client/taskShelf";

describe("the Tasks page's record on this phone", () => {
  it("reads what was saved, changes nothing before that, and saves each change", async () => {
    const io = { load: vi.fn(async () => ({ version: 1, cleared: { s: ["task:a"] }, seen: { s: ["task:b"] }, other: 1 })), save: vi.fn(async () => {}) };
    const shelf = new TaskShelf(io);
    shelf.clear({ s: ["task:x"] });
    expect(shelf.snapshot()).toMatchObject({ loaded: false, cleared: {} });
    await shelf.initialize();
    expect(shelf.snapshot()).toMatchObject({ loaded: true, cleared: { s: ["task:a"] }, seen: { s: ["task:b"] } });
    expect(io.save).not.toHaveBeenCalled();
    shelf.toggleCompleted("s");
    shelf.clear({ s: ["task:c"], t: ["task:d"] });
    expect(io.save).toHaveBeenLastCalledWith({ version: 1, cleared: { s: ["task:a", "task:c"], t: ["task:d"] }, seen: { s: ["task:b"] } });
    // Cleared, its Completed folds again.
    expect(shelf.snapshot().completedOpen.has("s")).toBe(false);
    shelf.clear({ s: ["task:c"] });
    expect(io.save).toHaveBeenCalledTimes(1);
    shelf.restore("s", ["task:a"]);
    expect(shelf.snapshot().cleared).toEqual({ t: ["task:d"], s: ["task:c"] });
    shelf.see("s", ["task:b"]);
    expect(io.save).toHaveBeenCalledTimes(2);
    shelf.see("u", ["task:e"]);
    expect(io.save).toHaveBeenLastCalledWith({ version: 1, cleared: { t: ["task:d"], s: ["task:c"] }, seen: { s: ["task:b"], u: ["task:e"] } });
    // Folding is for this run of the app only.
    shelf.toggleGroup("s");
    expect(shelf.snapshot().folded.has("s")).toBe(true);
    expect(io.save).toHaveBeenCalledTimes(3);
  });

  it("starts empty from an unreadable record and keeps working when a save fails", async () => {
    const shelf = new TaskShelf({ load: async () => { throw new Error("invalid"); }, save: vi.fn(async () => { throw new Error("storage"); }) });
    await shelf.initialize();
    expect(shelf.snapshot()).toMatchObject({ loaded: true, cleared: {}, seen: {} });
    shelf.clear({ s: ["task:a"] });
    await Promise.resolve();
    expect(shelf.snapshot().cleared).toEqual({ s: ["task:a"] });
    expect(readTaskShelf({ cleared: { s: [1] }, seen: "x" })).toEqual({ version: 1, cleared: {}, seen: {} });
    expect(readTaskShelf(null)).toEqual({ version: 1, cleared: {}, seen: {} });
  });
});
