// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { TurnDuration } from "./TurnDuration";

afterEach(() => { cleanup(); vi.useRealTimers(); });

it("ticks a live turn and freezes at the host's duration on cancellation or completion", () => {
  vi.useFakeTimers();
  vi.setSystemTime(10000);
  const { rerender } = render(<TurnDuration active timing={{ startedAtUnixMs: 1000 }} />);
  expect(screen.getByText("Worked for 9s")).toBeTruthy();
  act(() => vi.advanceTimersByTime(2000));
  expect(screen.getByText("Worked for 11s")).toBeTruthy();
  rerender(<TurnDuration active={false} timing={{ startedAtUnixMs: 1000, elapsedMs: 10500 }} />);
  act(() => vi.advanceTimersByTime(60000));
  expect(screen.getByText("Worked for 10s")).toBeTruthy();
  expect(vi.getTimerCount()).toBe(0);
});

it("omits unavailable, interrupted and invalid measurements", () => {
  const { container, rerender } = render(<TurnDuration active />);
  expect(container.textContent).toBe("");
  rerender(<TurnDuration active={false} timing={{ startedAtUnixMs: 1 }} />);
  expect(container.textContent).toBe("");
  rerender(<TurnDuration active={false} timing={{ startedAtUnixMs: 1, elapsedMs: -10 }} />);
  expect(container.textContent).toBe("");
});

it.each([
  ["en", "Worked for 9m 38s"], ["zh-Hans", "用时 9分钟 38秒"], ["ja", "所要時間 9分 38秒"],
] as const)("formats a replayed duration in %s", (locale, label) => {
  render(<LocaleProvider locale={locale}><TurnDuration active={false} timing={{ startedAtUnixMs: 1, elapsedMs: 578000 }} /></LocaleProvider>);
  expect(screen.getByText(label)).toBeTruthy();
});

it("formats hours and subsecond measurements", () => {
  const { rerender } = render(<TurnDuration active={false} timing={{ startedAtUnixMs: 1, elapsedMs: 3601000 }} />);
  expect(screen.getByText("Worked for 1h 1s")).toBeTruthy();
  rerender(<TurnDuration active={false} timing={{ startedAtUnixMs: 1, elapsedMs: 20 }} />);
  expect(screen.getByText("Worked for less than a second")).toBeTruthy();
});
