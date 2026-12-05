import { describe, expect, it } from "vitest";

import type { SessionTasks } from "./generated/SessionTasks";
import { keptShelfRecord, readShelfRecord, shelveTasks, taskKey, updateKey, withoutShelfKeys, withShelfKeys } from "./taskShelf";

const tasks: SessionTasks = {
  observing: true,
  items: [
    { id: "a", description: "First", ambient: false, status: "completed" },
    { id: "b", description: "Failed child", ambient: false, kind: "subagent", status: "failed" },
    { id: "c", description: "Held", ambient: false, kind: "workflow", status: "paused", resumable: true },
    { id: "d", description: "Running", ambient: false, status: "running" },
  ],
  liveBackground: [{ id: "d", description: "Running", ambient: false }, { id: "e", description: "Only live", ambient: true }],
  lastMessage: "Done.",
};
const ids = (list: Array<{ id: string }>) => list.map((task) => task.id);

describe("the task shelf", () => {
  it("puts what is at hand on top, the newest first, and the rest under Completed", () => {
    const shelf = shelveTasks(tasks, { observed: true, raised: new Set([taskKey("b")]) });
    expect(ids(shelf.atHand)).toEqual(["e", "d", "c", "b"]);
    expect(ids(shelf.finished)).toEqual(["a"]);
    expect(shelf.update).toBe("Done.");
    expect(shelf.clearable).toEqual([taskKey("a"), updateKey("Done.")]);
    expect(shelf.empty).toBe(false);
    // A failure looked at is finished like the rest.
    expect(ids(shelveTasks(tasks, { observed: true }).finished)).toEqual(["b", "a"]);
  });

  it("trusts nothing to run where the tasks are not observed", () => {
    const shelf = shelveTasks(tasks, { observed: false });
    expect(shelf.live.size).toBe(0);
    expect(ids(shelf.atHand)).toEqual([]);
    expect(ids(shelf.finished)).toEqual(["e", "d", "c", "b", "a"]);
  });

  it("leaves out what was cleared until it is at hand again", () => {
    const cleared = new Set([taskKey("a"), taskKey("b"), taskKey("d"), updateKey("Done.")]);
    const shelf = shelveTasks(tasks, { observed: true, cleared });
    expect(ids(shelf.finished)).toEqual([]);
    expect(shelf.update).toBeUndefined();
    expect(shelf.clearable).toEqual([]);
    // Running again, it is listed, and the shelf says it came back.
    expect(ids(shelf.atHand)).toEqual(["e", "d", "c"]);
    expect(shelf.returned).toEqual([taskKey("d")]);
    // The Agent's next word is a new one.
    expect(shelveTasks({ ...tasks, lastMessage: "Again." }, { observed: true, cleared }).update).toBe("Again.");
  });

  it("is empty with nothing to list, but not while an observation failed", () => {
    expect(shelveTasks(undefined, { observed: true }).empty).toBe(true);
    expect(shelveTasks(null, { observed: false }).empty).toBe(true);
    const done = { observing: false, items: [{ id: "a", description: "Old", ambient: false, status: "completed" }], liveBackground: [] };
    expect(shelveTasks(done, { observed: false, cleared: new Set([taskKey("a")]) }).empty).toBe(true);
    expect(shelveTasks({ ...done, items: [], observationError: "timed out" }, { observed: false }).empty).toBe(false);
  });

  it("keys an update by its words", () => {
    expect(updateKey("Done.")).toBe(updateKey("Done."));
    expect(updateKey("Done.")).not.toBe(updateKey("Done!"));
    expect(updateKey("")).toMatch(/^update:0:/);
  });

  it("keeps a bounded record, the latest changed last", () => {
    let record = withShelfKeys({}, "s1", ["task:a", "task:a", "task:b"]);
    expect(record).toEqual({ s1: ["task:a", "task:b"] });
    expect(withShelfKeys(record, "s1", ["task:b"])).toBe(record);
    record = withShelfKeys(record, "s2", ["task:x"]);
    record = withShelfKeys(record, "s1", ["task:c"]);
    expect(Object.keys(record)).toEqual(["s2", "s1"]);
    expect(withoutShelfKeys(record, "s1", ["task:z"])).toBe(record);
    expect(withoutShelfKeys(record, "s2", ["task:x"])).toEqual({ s1: ["task:a", "task:b", "task:c"] });
    // At most 300 keys a conversation, the latest kept; at most 100 conversations.
    const many = withShelfKeys({}, "s", Array.from({ length: 305 }, (_, n) => `task:${n}`));
    expect(many.s).toHaveLength(300);
    expect(many.s[0]).toBe("task:5");
    const wide = keptShelfRecord(Object.fromEntries(Array.from({ length: 103 }, (_, n) => [`c${n}`, ["task:t"]])));
    expect(Object.keys(wide)).toHaveLength(100);
    expect(wide.c2).toBeUndefined();
    expect(wide.c102).toEqual(["task:t"]);
  });

  it("reads only keys by conversation from storage", () => {
    expect(readShelfRecord({ s: ["task:a"], bad: [1], worse: "task:b" })).toEqual({ s: ["task:a"] });
    expect(readShelfRecord(["task:a"])).toEqual({});
    expect(readShelfRecord(null)).toEqual({});
  });
});
