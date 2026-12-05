// @vitest-environment jsdom
import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { callAgentd } from "./rpc";
import { useSessionContext } from "./sessionContext";
import { CLAUDE } from "./sessionContext.test.fixtures";

vi.mock("./rpc", () => ({ callAgentd: vi.fn(), listenAgentdNotifications: vi.fn(async () => () => undefined) }));
afterEach(() => vi.clearAllMocks());

// An Antigravity conversation's snapshot carries no reading of its own: its
// ring showed as the gauge until the card was opened once. Opening the conversation asks the service.
it("reads the conversation's context when it opens, not only when the card does", async () => {
  vi.mocked(callAgentd).mockResolvedValue(CLAUDE as never);
  const { result, rerender } = renderHook(({ id, connected }) => useSessionContext(id, connected), { initialProps: { id: "s1" as string | undefined, connected: true } });
  await waitFor(() => expect(result.current.reading).toEqual(CLAUDE));
  expect(callAgentd).toHaveBeenCalledWith("session.context", { sessionId: "s1" });
  // Nothing to ask while disconnected, and nothing kept from the last one.
  rerender({ id: "s2", connected: false });
  await waitFor(() => expect(result.current.reading).toBeUndefined());
  expect(callAgentd).toHaveBeenCalledTimes(1);
});
