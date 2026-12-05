// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AgentKind } from "./generated/AgentKind";
import { callAgentd } from "./rpc";
import { SEEN_AFTER_MS, useReadMarks } from "./useReadMarks";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));

let focused = true;
function Probe({ sessionId, agent = "codex", turn = 0, connected = true }: { sessionId?: string; agent?: AgentKind; turn?: number; connected?: boolean }) {
  useReadMarks(sessionId, agent, turn, connected);
  return null;
}
const marks = () => vi.mocked(callAgentd).mock.calls.filter(([method]) => method === "session.markRead").map(([, params]) => params);
const wait = (ms: number) => act(async () => { vi.advanceTimersByTime(ms); });

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(callAgentd).mockReset();
  vi.mocked(callAgentd).mockResolvedValue({ marked: true });
  focused = true;
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("marks a Codex conversation seen once it has stayed in view, and again after each of its turns", async () => {
  const view = render(<Probe sessionId="a" />);
  await wait(SEEN_AFTER_MS - 1);
  expect(marks()).toEqual([]);
  await wait(1);
  expect(marks()).toEqual([{ sessionId: "a" }]);
  // Brought forward again with nothing new: nothing more is asked.
  await act(async () => { window.dispatchEvent(new Event("focus")); });
  await wait(SEEN_AFTER_MS);
  expect(marks()).toHaveLength(1);
  view.rerender(<Probe sessionId="a" turn={7} />);
  await wait(SEEN_AFTER_MS);
  expect(marks()).toEqual([{ sessionId: "a" }, { sessionId: "a" }]);
});

it("waits for the window to come back in front before a turn that ended behind it counts as seen", async () => {
  focused = false;
  render(<Probe sessionId="a" turn={3} />);
  await wait(SEEN_AFTER_MS * 2);
  expect(marks()).toEqual([]);
  focused = true;
  await act(async () => { window.dispatchEvent(new Event("focus")); });
  await wait(SEEN_AFTER_MS);
  expect(marks()).toEqual([{ sessionId: "a" }]);
});

it("asks nothing for a glance, another Agent, or a disconnected window", async () => {
  const view = render(<Probe sessionId="a" />);
  await wait(SEEN_AFTER_MS / 2);
  view.rerender(<Probe sessionId="b" agent="claude" />);
  await wait(SEEN_AFTER_MS * 2);
  view.rerender(<Probe sessionId="c" connected={false} />);
  await wait(SEEN_AFTER_MS * 2);
  view.rerender(<Probe />);
  await wait(SEEN_AFTER_MS * 2);
  expect(marks()).toEqual([]);
});
