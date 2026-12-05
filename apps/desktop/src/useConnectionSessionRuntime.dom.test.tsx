// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { useConnectionSessionRuntime } from "./useConnectionSessionRuntime";

describe("useConnectionSessionRuntime", () => {
  it("clears the active transcript and identity as one owned reset", () => {
    const { result } = renderHook(() => useConnectionSessionRuntime());
    act(() => {
      result.current.setConnection("connected");
      result.current.activeSessionIdRef.current = "session-one";
      result.current.hydratingSessionEventsRef.current = { sessionId: "session-one", events: [] };
      result.current.setEvents([{ seq: 1, sessionId: "session-one", event: { type: "agent_message_chunk", text: "stale" } }]);
      result.current.setConversationTurns([{ turnId: "turn-one", prompt: "stale", attachments: [] }]);
      result.current.setRecoveryNotice("stale");
      result.current.setConfigChanging("model");
    });

    act(() => result.current.resetConnection());

    expect(result.current.connection).toBe("disconnected");
    expect(result.current.activeSessionIdRef.current).toBeUndefined();
    expect(result.current.hydratingSessionEventsRef.current).toBeUndefined();
    expect(result.current.events).toEqual([]);
    expect(result.current.conversationTurns).toEqual([]);
    expect(result.current.recoveryNotice).toBeUndefined();
    expect(result.current.configChanging).toBeUndefined();
    expect(result.current.liveSessionIds.size).toBe(0);
  });
});
