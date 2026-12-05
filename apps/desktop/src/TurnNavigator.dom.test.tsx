// @vitest-environment jsdom
import { createRef } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import { TurnNavigator } from "./TurnNavigator";

afterEach(cleanup);

const turns = [
  { turnId: "turn-1", prompt: "Explain the repository", assistantText: "It is a desktop workbench.", status: "completed", running: false },
  { turnId: "turn-2", prompt: "Fix the build", assistantText: "The compiler stopped.", status: "failed", running: false },
  { turnId: "turn-3", prompt: "Run the tests", assistantText: "", running: true },
];

/** A transcript scroller `scrollHeight` over `clientHeight` tall. */
function scroller(scrollHeight: number, clientHeight: number) {
  const ref = createRef<HTMLDivElement>();
  const element = document.createElement("div");
  Object.defineProperty(element, "scrollHeight", { value: scrollHeight });
  Object.defineProperty(element, "clientHeight", { value: clientHeight });
  (ref as { current: HTMLDivElement | null }).current = element;
  return ref;
}

it("comes into sight at the edge of a long conversation, with a card for the line pointed at", () => {
  const { container } = render(<TurnNavigator onNavigate={() => undefined} scroller={scroller(4000, 800)} turns={turns} />);
  const nav = container.querySelector(".turn-navigator")!;
  expect(nav.classList.contains("revealed")).toBe(false);
  fireEvent.pointerEnter(container.querySelector(".turn-navigator-rail")!);
  expect(nav.classList.contains("revealed")).toBe(true);
  fireEvent.pointerEnter(screen.getByRole("button", { name: "Jump to turn 2: Fix the build" }));
  const card = screen.getByRole("tooltip");
  // The prompt first, the turn and its state beside it, the answer's start under it.
  expect(card.querySelector("strong")?.textContent).toBe("Fix the build");
  expect(card.querySelector("small")?.textContent).toBe("Turn 2 · Failed");
  expect(card.querySelector(".turn-navigator-preview-answer")?.textContent).toBe("The compiler stopped.");
  fireEvent.pointerLeave(container.querySelector(".turn-navigator-rail")!);
  expect(nav.classList.contains("revealed")).toBe(false);
  expect(screen.queryByRole("tooltip")).toBeNull();
});

it("stays out of sight where the whole conversation fits its view, but answers a key", () => {
  const { container } = render(<TurnNavigator onNavigate={() => undefined} scroller={scroller(600, 800)} turns={turns} />);
  fireEvent.pointerEnter(container.querySelector(".turn-navigator-rail")!);
  expect(container.querySelector(".turn-navigator")!.classList.contains("revealed")).toBe(false);
  fireEvent.pointerEnter(screen.getByRole("button", { name: "Jump to turn 1: Explain the repository" }));
  expect(screen.queryByRole("tooltip")).toBeNull();
  // Reached from the keyboard, a line shows its card all the same.
  fireEvent.focus(screen.getByRole("button", { name: "Jump to turn 3: Run the tests" }));
  expect(screen.getByRole("tooltip").querySelector("small")?.textContent).toBe("Turn 3 · Working");
});
