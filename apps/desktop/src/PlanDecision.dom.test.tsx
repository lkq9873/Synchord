// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import { PlanDecision } from "./PlanDecision";

afterEach(cleanup);

// Codex's own three ways on from a finished plan (0.169.0's
// "Implement this plan?"), one press at a time.
it("offers Codex's three ways on, and waits on the one pressed", () => {
  const onDecide = vi.fn();
  const { rerender } = render(<LocaleProvider locale="zh-Hans"><PlanDecision freshUnavailable={false} onDecide={onDecide} /></LocaleProvider>);
  expect(screen.getByText("要照这个计划做吗？")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "照计划做" }));
  fireEvent.click(screen.getByRole("button", { name: "在新对话里照计划做" }));
  fireEvent.click(screen.getByRole("button", { name: "留在计划模式" }));
  expect(onDecide.mock.calls.map(([decision]) => decision)).toEqual(["implement", "implement_fresh", "keep_planning"]);
  rerender(<LocaleProvider locale="zh-Hans"><PlanDecision deciding="implement" freshUnavailable={false} onDecide={onDecide} /></LocaleProvider>);
  expect(screen.getByRole("button", { name: "正在开始…" })).toBeTruthy();
  expect(screen.getAllByRole("button").every((button) => (button as HTMLButtonElement).disabled)).toBe(true);
});

it("carries a plan out in place only outside a project, and offers a conversation a failed start made", () => {
  const onOpenPrepared = vi.fn();
  render(<LocaleProvider locale="en"><PlanDecision failure="Codex refused the mode change" freshUnavailable onDecide={vi.fn()} onOpenPrepared={onOpenPrepared} /></LocaleProvider>);
  expect((screen.getByRole("button", { name: "Carry it out in a fresh conversation" }) as HTMLButtonElement).disabled).toBe(true);
  expect(screen.getByText("A conversation outside a project carries a plan out here only.")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("It did not start: Codex refused the mode change");
  fireEvent.click(screen.getByRole("button", { name: "Open the conversation it made" }));
  expect(onOpenPrepared).toHaveBeenCalledOnce();
});
