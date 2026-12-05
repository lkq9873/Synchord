/**
 * The start page's Agent menu as the tests read it: the panel beside the Agent pointed at lists its start choices
 * a row each, a row's options open in a block beside it on a click, and the
 * changed ones are tags under the box.
 */
import { fireEvent, waitFor, within } from "@testing-library/react";
import { expect } from "vitest";

/** The start page's Agent button. */
export const agentTrigger = () => document.querySelector<HTMLButtonElement>(".new-conversation .agent-picker-trigger");
/** An Agent's row in the open menu. */
export const agentRow = (agent: string) => document.querySelector<HTMLButtonElement>(`.agent-picker-menu [role="option"][data-agent="${agent}"]`);
/** The panel beside the Agent pointed at: its start choices, a row each. */
export const startPanel = () => document.querySelector<HTMLElement>(".agent-picker-beside:not(.agent-picker-options)");
/** The panel's rows, by their choices' ids. */
export const startRowIds = () => [...startPanel()?.querySelectorAll<HTMLElement>("[data-setting]") ?? []].map((row) => row.dataset.setting);
/** A row of the panel, by its choice's id. */
export const startRow = (id: string) => startPanel()?.querySelector<HTMLButtonElement>(`[data-setting="${id}"]`) ?? null;
/** What a row says its choice is. */
export const startValue = (id: string) => startRow(id)?.querySelector(".model-menu-value")?.textContent;
/** The block of options open beside a row. */
export const startOptions = () => document.querySelector<HTMLElement>(".agent-picker-options");

/** Opens a row's options beside it, the menu open already; resolves to their list once it is there. */
export async function openStartSetting(id: string, list: string) {
  await waitFor(() => expect(startRow(id)).not.toBeNull());
  if (startRow(id)!.getAttribute("aria-expanded") !== "true") fireEvent.click(startRow(id)!);
  return waitFor(() => within(startOptions()!).getByRole("listbox", { name: list }));
}

/** Opens the Agent menu, then a row's options beside the Agent it opens on. */
export async function openStartMenu(id: string, list: string) {
  if (!startPanel()) fireEvent.click(agentTrigger()!);
  return openStartSetting(id, list);
}

/** Escape until the menu is closed: the options' block first, then the menu. */
export function closeStartMenu() {
  for (let i = 0; i < 2 && document.querySelector(".agent-picker-menu"); i += 1) {
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
  }
  expect(document.querySelector(".agent-picker-menu")).toBeNull();
}

/** The tags under the box: what each says. */
export const startTags = () => [...document.querySelectorAll<HTMLElement>(".new-conversation .start-setting-tag")].map((tag) => tag.firstElementChild?.textContent);
/** A tag under the box, by its choice's id. */
export const startTag = (id: string) => document.querySelector<HTMLElement>(`.new-conversation .start-setting-tag[data-setting="${id}"]`);
/** Puts a choice back to its default with its tag's ×. */
export const resetStartTag = (id: string) => fireEvent.click(startTag(id)!.querySelector("button")!);
