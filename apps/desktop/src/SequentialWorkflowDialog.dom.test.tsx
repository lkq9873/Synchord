// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SequentialWorkflowDialog } from "./SequentialWorkflowDialog";
import { uiTextFor } from "./i18n";
import { LocaleProvider } from "./locale";
import { implementReviewReviseRecipe } from "./sequentialRecipes";
import { applySequentialTurnCompleted, beginSequentialStep, bindPreparedPrompt, startSequentialRun } from "./sequentialWorkflow";
import type { DurableSession } from "./generated/DurableSession";

afterEach(() => { cleanup(); localStorage.clear(); });
const sessions: DurableSession[] = ["a", "b"].map((id) => ({ sessionId: id, workspaceRoot: id, workspacePath: `/work/${id}`, agent: id === "a" ? "codex" : "claude", agentVersion: "1", transport: "acp", title: id, favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 1 }));
const live = new Set(["a", "b"]);
const activity = { a: "ready", b: "ready" } as const;

it("updates the open inspector to the newly prepared review prompt without sending it", async () => {
  const result = startSequentialRun(implementReviewReviseRecipe("Review", "a", "b"), "Implement the first step", sessions, live, activity);
  if ("error" in result) throw new Error(result.error.message);
  const onSendStep = vi.fn(async () => "review-turn");
  const onRunChange = vi.fn();
  const props = { activity, liveSessionIds: live, onAlign: vi.fn(), onCancelTurn: vi.fn(async () => true), onClose: vi.fn(), onRunChange, onSendStep, sessions, taskPrompt: "" };
  const view = render(<LocaleProvider locale="zh-Hans"><SequentialWorkflowDialog {...props} run={result.run} /></LocaleProvider>);
  expect((screen.getByRole("textbox", { name: "这一步要发送的内容" }) as HTMLTextAreaElement).value).toBe("Implement the first step");
  const waiting = applySequentialTurnCompleted(beginSequentialStep(result.run, "impl-turn"), "a", "impl-turn", "completed", false);
  const next = bindPreparedPrompt(waiting, "Review ONLY the implementation changes");
  view.rerender(<LocaleProvider locale="zh-Hans"><SequentialWorkflowDialog {...props} run={next} /></LocaleProvider>);
  await waitFor(() => expect((screen.getByRole("textbox", { name: "这一步要发送的内容" }) as HTMLTextAreaElement).value).toBe("Review ONLY the implementation changes"));
  expect(screen.getByText("已完成")).not.toBeNull();
  expect(screen.getByText("待发送")).not.toBeNull();
  expect(onSendStep).not.toHaveBeenCalled();
  fireEvent.change(screen.getByRole("textbox", { name: "这一步要发送的内容" }), { target: { value: "Review ONLY the implementation changes " } });
  view.rerender(<LocaleProvider locale="zh-Hans"><SequentialWorkflowDialog {...props} run={onRunChange.mock.calls.at(-1)?.[0]} /></LocaleProvider>);
  expect((screen.getByRole("textbox", { name: "这一步要发送的内容" }) as HTMLTextAreaElement).value).toBe("Review ONLY the implementation changes ");
  fireEvent.click(screen.getByRole("button", { name: uiTextFor("zh-Hans").sequential.sendStep }));
  await waitFor(() => expect(onSendStep).toHaveBeenCalledExactlyOnceWith("b", "Review ONLY the implementation changes"));
});
