// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { CLAUDE_NAME_ISSUE, ClaudeNameChoice, ClaudeNameRow } from "./ClaudeNameChoice";
import type { UserSettings } from "./generated/UserSettings";
import { LOCALES, uiTextFor } from "./i18n";

afterEach(cleanup);

const settings = (claudeRequestsAsSynchord?: boolean): UserSettings => ({
  hiddenBuiltinAgents: ["grok"], builtinAgentOrder: ["claude", "codex"], generateMuseTitles: false,
  ...(claudeRequestsAsSynchord === undefined ? {} : { claudeRequestsAsSynchord }),
});

/**
 * Asked before the first message to Claude Code, not after the allowance is
 * spent: both answers weigh the same, either is kept
 * whole with the other settings as they came, and the card then says where
 * the answer can be changed.
 */
it("asks once before Claude Code is used, with two answers of equal weight", async () => {
  const update = vi.fn(async () => undefined);
  const saved = vi.fn();
  const { rerender } = render(<ClaudeNameChoice connected onDismissSaved={vi.fn()} onSaved={saved} onUpdateSettings={update} saved={false} settings={settings()} />);
  const use = screen.getByRole("button", { name: "Use synchord" });
  const keep = screen.getByRole("button", { name: "Keep sdk-cli" });
  expect(use.className).toBe(keep.className);
  expect(screen.getByRole("link", { name: "Public issue #97074" }).getAttribute("href")).toBe(CLAUDE_NAME_ISSUE);
  fireEvent.click(keep);
  expect(update).toHaveBeenCalledWith({ ...settings(), claudeRequestsAsSynchord: false });
  await waitFor(() => expect(saved).toHaveBeenCalledTimes(1));

  // Answered: nothing in the way, and once a note of where to change it.
  rerender(<ClaudeNameChoice connected onDismissSaved={vi.fn()} onSaved={saved} onUpdateSettings={update} saved={false} settings={settings(false)} />);
  expect(document.querySelector(".claude-name-choice")).toBeNull();
  expect(screen.queryByRole("status")).toBeNull();
  const dismiss = vi.fn();
  rerender(<ClaudeNameChoice connected onDismissSaved={dismiss} onSaved={saved} onUpdateSettings={update} saved settings={settings(false)} />);
  expect(screen.getByRole("status").textContent).toContain("Settings → Agents → Claude Code");
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(dismiss).toHaveBeenCalledTimes(1);
});

it("cannot answer while the service is away, and keeps asking", () => {
  const update = vi.fn(async () => undefined);
  render(<ClaudeNameChoice connected={false} onDismissSaved={vi.fn()} onSaved={vi.fn()} onUpdateSettings={update} saved={false} settings={settings()} />);
  expect((screen.getByRole("button", { name: "Use synchord" }) as HTMLButtonElement).disabled).toBe(true);
  expect((screen.getByRole("button", { name: "Keep sdk-cli" }) as HTMLButtonElement).disabled).toBe(true);
});

it("keeps the choice on Claude Code's page in Settings, its risk on the row's face", () => {
  const update = vi.fn(async () => undefined);
  const { rerender } = render(<ul><ClaudeNameRow connected onUpdateSettings={update} settings={settings()} /></ul>);
  const box = screen.getByRole("checkbox", { name: "Let Synchord call Claude Code under its own name" }) as HTMLInputElement;
  expect(box.checked).toBe(false);
  expect(document.querySelector(".agent-page-row-detail")?.textContent).toContain("Anthropic has not said whether that is allowed");
  fireEvent.click(box);
  expect(update).toHaveBeenCalledWith({ ...settings(), claudeRequestsAsSynchord: true });
  rerender(<ul><ClaudeNameRow connected onUpdateSettings={update} settings={settings(true)} /></ul>);
  expect((screen.getByRole("checkbox") as HTMLInputElement).checked).toBe(true);
});

/**
 * The doubled count is Anthropic's, and is never said without its name, so
 * no line reads as Synchord charging more.
 */
it("never says the doubled count without saying it is Anthropic's", () => {
  const doubled = /twice|doubl|两倍|加倍|2 倍|倍で/;
  for (const locale of LOCALES) {
    const copy = uiTextFor(locale).claudeName;
    for (const [key, words] of Object.entries(copy)) {
      const sentences = words.split(/(?<=[.;。；])\s*/);
      for (const sentence of sentences.filter((sentence) => doubled.test(sentence))) {
        expect(sentence, `${locale} ${key}`).toMatch(/Anthropic/);
      }
    }
  }
});
