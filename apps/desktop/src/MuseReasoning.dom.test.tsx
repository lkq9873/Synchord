// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ComposerConfigPicker } from "./ComposerConfigPicker";
import { museReasoningNotice } from "./agentTransports";
import type { SessionConfigOption } from "./generated/SessionConfigOption";

afterEach(cleanup);
const description = "The current model catalog reports these reasoning tiers.";
function options(model: string, max = false): SessionConfigOption[] {
  return [
    { id: "model", name: "Model", currentValue: model, choices: [], changeBehavior: "live" },
    { id: "reasoning_effort", name: "Reasoning effort", currentValue: "xhigh", description,
      choices: (max ? ["high", "xhigh", "max"] : ["high", "xhigh"]).map((value) => ({ value, name: value })),
      changeBehavior: "live" },
  ];
}
const effortRow = () => screen.getAllByRole("button").find((button) => button.getAttribute("aria-haspopup") && /Reasoning effort/.test(button.textContent ?? ""))!;
it("shows the adapter capability explanation with the tiers, and only the reported ones", () => {
  const config = options("muse-spark-1.3");
  const onChange = vi.fn();
  render(<ComposerConfigPicker disabled={false} onChange={onChange} onNewSession={vi.fn()}
    options={config} notice={museReasoningNotice("muse", config)} />);
  // What explains the tiers is with them, beside the menu, not with the models.
  fireEvent.click(screen.getByTitle("Model and reasoning effort"));
  expect(screen.queryByRole("note")).toBeNull();
  fireEvent.mouseEnter(effortRow());
  expect(screen.getByRole("note").textContent).toBe(description);
  expect(screen.queryByRole("option", { name: /max/ })).toBeNull();
  expect(onChange).not.toHaveBeenCalled();
});
it("sends the reported max value without translating it to ultra", () => {
  const config = options("muse-spark-1.3", true);
  const onChange = vi.fn();
  render(<ComposerConfigPicker disabled={false} onChange={onChange} onNewSession={vi.fn()}
    options={config} notice={museReasoningNotice("muse", config)} />);
  fireEvent.click(screen.getByTitle("Model and reasoning effort"));
  fireEvent.mouseEnter(effortRow());
  expect(screen.getByRole("note").textContent).toBe(description);
  fireEvent.click(screen.getByRole("option", { name: /max/ }));
  expect(onChange).toHaveBeenCalledExactlyOnceWith("reasoning_effort", "max");
});
it("does not guess a restriction from model names or missing catalog evidence", () => {
  const unknown = options("future-model");
  unknown[1].choices = [];
  unknown[1].description = "Muse's catalog does not describe this model.";
  expect(museReasoningNotice("muse", unknown)).toBe(unknown[1].description);
  unknown[1].description = undefined;
  expect(museReasoningNotice("muse", unknown)).toBeUndefined();
  expect(museReasoningNotice("codex", options("muse-spark-1.3-contributor"))).toBeUndefined();
});
