// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ConversationTitleRow } from "./ConversationTitlesCard";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { UserSettings } from "./generated/UserSettings";

afterEach(cleanup);

const codex: AgentDescriptor = {
  id: "codex", name: "Codex", available: true, capabilities: [], reasoningEfforts: ["low", "medium", "high", "xhigh"], transports: [],
  models: ["gpt-6-sol", "gpt-6-luna"],
  modelDetails: [{ id: "gpt-6-sol", name: "GPT-6 Sol" }, { id: "gpt-6-luna", name: "GPT-6 Luna" }],
  modelReasoningEfforts: [{ model: "gpt-6-sol", efforts: ["high", "low", "medium"] }, { model: "gpt-6-luna", efforts: ["low", "medium"] }],
};
const muse: AgentDescriptor = {
  id: "muse", name: "Muse Code", available: true, capabilities: [], reasoningEfforts: [], transports: [],
  models: ["muse-wonder-1.0", "muse-spark-1.2"],
  modelReasoningEfforts: [{ model: "muse-wonder-1.0", efforts: ["minimal", "low", "high", "max"] }, { model: "muse-spark-1.2", efforts: ["minimal", "high"] }],
};
const base: UserSettings = { hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "muse"], titleModels: {} };

function show(settings: UserSettings = base, connected = true) {
  const onUpdateSettings = vi.fn(async (_settings: UserSettings) => undefined);
  // Each on its Agent's page in Settings; both here, as one settings document holds them.
  render(<ul>{[codex, muse].map((agent) => <ConversationTitleRow agent={agent} connected={connected} key={agent.id} onUpdateSettings={onUpdateSettings} settings={settings} />)}</ul>);
  return onUpdateSettings;
}

/** Each Agent's switch with its own model and effort beneath it. */
function choiceOf(label: RegExp) {
  const row = screen.getByRole("checkbox", { name: label }).closest(".title-choice") as HTMLElement;
  return {
    toggle: within(row).getByRole("checkbox") as HTMLInputElement,
    // A select's label also reads out its chosen option.
    model: within(row).queryByRole("combobox", { name: /^Model/ }) as HTMLSelectElement | null,
    effort: within(row).queryByRole("combobox", { name: /^Reasoning effort/ }) as HTMLSelectElement | null,
  };
}

describe("conversation titles on Codex's and Muse Code's pages in Settings", () => {
  /**
   * Muse Code titled like Codex, a cheap model asked
   * once, with its own switch; and the model and effort of either request
   * chosen, automatic until someone chooses.
   */
  it("gives Codex and Muse Code a switch each, on until turned off, with the automatic choice shown", () => {
    show();
    for (const label of [/Codex/, /Muse Code/]) {
      const { toggle, model, effort } = choiceOf(label);
      expect(toggle.checked).toBe(true);
      expect(model?.value).toBe("");
      expect(model?.selectedOptions[0].textContent).toBe("Automatic (cheapest model, lowest effort)");
      // No model chosen, so no effort to choose of it.
      expect(effort?.disabled).toBe(true);
      expect(effort?.selectedOptions[0].textContent).toBe("Automatic (lowest)");
    }
    expect(within(choiceOf(/Codex/).model!).getAllByRole("option").map((option) => option.textContent)).toEqual(["Automatic (cheapest model, lowest effort)", "GPT-6 Sol", "GPT-6 Luna"]);
  });

  it("turns one Agent's titles off without choosing the other's, and hides what no longer applies", () => {
    const update = show();
    fireEvent.click(choiceOf(/Muse Code/).toggle);
    expect(update).toHaveBeenLastCalledWith(expect.objectContaining({ generateMuseTitles: false }));
    expect(update.mock.lastCall?.[0]).not.toHaveProperty("generateSessionTitles");
    cleanup();
    show({ ...base, generateMuseTitles: false });
    const off = choiceOf(/Muse Code/);
    expect(off.toggle.checked).toBe(false);
    expect(off.model).toBeNull();
    expect(choiceOf(/Codex/).model).not.toBeNull();
  });

  it("sends a chosen model and effort whole, keeping the other Agent's choice", () => {
    const kept = { muse: { model: "muse-wonder-1.0", effort: "low" } };
    const update = show({ ...base, titleModels: kept });
    const codexChoice = choiceOf(/Codex/);
    fireEvent.change(codexChoice.model!, { target: { value: "gpt-6-sol" } });
    expect(update).toHaveBeenLastCalledWith(expect.objectContaining({ titleModels: { ...kept, codex: { model: "gpt-6-sol" } } }));
    cleanup();
    const next = show({ ...base, titleModels: { ...kept, codex: { model: "gpt-6-sol" } } });
    const chosen = choiceOf(/Codex/);
    expect(chosen.effort?.disabled).toBe(false);
    // The model's own tiers, lowest first, after the automatic one.
    expect(within(chosen.effort!).getAllByRole("option").map((option) => option.textContent)).toEqual(["Automatic (lowest)", "low", "medium", "high"]);
    fireEvent.change(chosen.effort!, { target: { value: "high" } });
    expect(next).toHaveBeenLastCalledWith(expect.objectContaining({ titleModels: { ...kept, codex: { model: "gpt-6-sol", effort: "high" } } }));
    // Back to automatic takes the choice out, effort and all.
    fireEvent.change(chosen.model!, { target: { value: "" } });
    expect(next.mock.lastCall?.[0].titleModels).toEqual({ ...kept, codex: undefined });
  });

  it("says what is used instead of a model or an effort that is no longer offered", () => {
    show({ ...base, titleModels: { codex: { model: "gpt-5.5", effort: "high" }, muse: { model: "muse-spark-1.2", effort: "xhigh" } } });
    const gone = choiceOf(/Codex/);
    expect(gone.model?.value).toBe("gpt-5.5");
    expect(gone.model?.selectedOptions[0].textContent).toBe("gpt-5.5 (no longer offered: automatic is used)");
    expect(gone.effort?.disabled).toBe(true);
    const tier = choiceOf(/Muse Code/);
    expect(tier.effort?.value).toBe("xhigh");
    expect(tier.effort?.selectedOptions[0].textContent).toBe("xhigh (no longer offered: automatic is used)");
  });

  it("is read-only while agentd is offline", () => {
    show(base, false);
    const { toggle, model, effort } = choiceOf(/Codex/);
    expect([toggle.disabled, model?.disabled, effort?.disabled]).toEqual([true, true, true]);
  });
});
