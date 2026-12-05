// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const rpc = vi.hoisted(() => ({ handlers: [] as ((event: { method: string; params: unknown }) => void)[], stopped: 0 }));
vi.mock("./rpc", () => ({
  listenAgentdNotifications: async (handler: (event: { method: string; params: unknown }) => void) => {
    rpc.handlers.push(handler);
    return () => { rpc.stopped += 1; rpc.handlers = rpc.handlers.filter((entry) => entry !== handler); };
  },
}));
import { FILE_NOTICE_SETTLE_MS, useFilesChangedSeq } from "./filesChanged";

beforeEach(() => { vi.useFakeTimers(); rpc.handlers = []; rpc.stopped = 0; });
afterEach(() => { vi.useRealTimers(); });

const notice = (sessionId: string, seq: number, type = "files_changed") => ({ method: "session.event",
  params: { event: { sessionId, seq, turnId: "t", event: type === "files_changed" ? { type, kind: "Modify", paths: ["/w/a.ts"] } : { type } } } });
const send = (event: ReturnType<typeof notice>) => act(() => { for (const handler of rpc.handlers) handler(event); });

// Grok Build's file notices: a burst during a turn is one refresh
// of the Changes panel, and another conversation's notices are not this one's.
it("gathers a burst of this conversation's file notices into one key", async () => {
  const { result } = renderHook(() => useFilesChangedSeq("s1"));
  await act(async () => { await Promise.resolve(); });
  expect(result.current).toBe(0);
  send(notice("s1", 5)); send(notice("s1", 6)); send(notice("s2", 40)); send(notice("s1", 9, "turn_started"));
  await act(async () => { vi.advanceTimersByTime(FILE_NOTICE_SETTLE_MS - 1); });
  expect(result.current).toBe(0);
  send(notice("s1", 7));
  await act(async () => { vi.advanceTimersByTime(FILE_NOTICE_SETTLE_MS); });
  expect(result.current).toBe(7);
});

it("starts again for another conversation and stops listening when it goes", async () => {
  const { result, rerender, unmount } = renderHook(({ id }) => useFilesChangedSeq(id), { initialProps: { id: "s1" as string | undefined } });
  await act(async () => { await Promise.resolve(); });
  send(notice("s1", 3));
  await act(async () => { vi.advanceTimersByTime(FILE_NOTICE_SETTLE_MS); });
  expect(result.current).toBe(3);
  rerender({ id: "s2" });
  await act(async () => { await Promise.resolve(); });
  expect(result.current).toBe(0);
  expect(rpc.stopped).toBe(1);
  unmount();
  expect(rpc.stopped).toBe(2);
});
