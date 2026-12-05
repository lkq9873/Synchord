// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { SessionTasks } from "./generated/SessionTasks";
import { useBackgroundShelf } from "./useBackgroundShelf";

const tasks: SessionTasks = { observing: true, liveBackground: [], items: [
  { id: "child", description: "Child", ambient: false, kind: "subagent", status: "failed" },
  { id: "lint", description: "Lint", ambient: false, kind: "local_bash", status: "completed", exitCode: 0 },
] };

describe("the background view's shelf", () => {
  let store: Map<string, string>;
  beforeEach(() => {
    store = new Map();
    vi.stubGlobal("localStorage", { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => { store.set(key, value); } });
  });
  afterEach(() => { vi.unstubAllGlobals(); });

  it("keeps a failure on top while the view that showed it stays open, and under Completed once it opens again", () => {
    const { result, rerender } = renderHook(({ open }) => useBackgroundShelf("s", tasks, undefined, open), { initialProps: { open: false } });
    expect([...result.current.raised]).toEqual(["task:child"]);
    expect(result.current.seen.size).toBe(0);
    rerender({ open: true });
    // Looked at: the mark no longer warns, and the view keeps it on top.
    expect([...result.current.seen]).toEqual(["task:child"]);
    expect([...result.current.raised]).toEqual(["task:child"]);
    rerender({ open: false });
    rerender({ open: true });
    expect(result.current.raised.size).toBe(0);
  });

  it("keeps what was cleared across starts, and lists a cleared task again once it runs again", () => {
    const first = renderHook(() => useBackgroundShelf("s", tasks, undefined, true));
    act(() => first.result.current.clear(["task:lint"]));
    expect([...first.result.current.cleared]).toEqual(["task:lint"]);
    first.unmount();
    const { result, rerender } = renderHook(({ list }) => useBackgroundShelf("s", list, undefined, true), { initialProps: { list: tasks } });
    expect([...result.current.cleared]).toEqual(["task:lint"]);
    // Elsewhere, nothing is cleared.
    expect(renderHook(() => useBackgroundShelf("other", tasks, undefined, true)).result.current.cleared.size).toBe(0);
    rerender({ list: { ...tasks, liveBackground: [{ id: "lint", description: "Lint", ambient: false }] } });
    expect(result.current.cleared.size).toBe(0);
    expect(JSON.parse(store.get("synchord.desktop.clearedBackgroundTasks.v1")!)).toEqual({});
  });
});
