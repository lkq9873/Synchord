// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ExperimentalFeaturesDialog } from "./ExperimentalFeaturesDialog";
import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const sleep = { name: "prevent_idle_sleep", displayName: "Prevent sleep while running", description: "Keep the computer awake while Codex works.", enabled: false, defaultEnabled: false };
const history = { name: "analytics_plan_history", displayName: "Analytics plan history", enabled: false, defaultEnabled: false };

describe("Codex's experimental features", () => {
  it("lists the features in beta and switches one in Codex's configuration", async () => {
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.experimentalFeatures.set"
      ? { features: [{ ...sleep, enabled: true }, history] }
      : { features: [sleep, history] });
    render(<LocaleProvider locale="en"><ExperimentalFeaturesDialog onClose={() => undefined} sessionId="s" /></LocaleProvider>);
    const box = await screen.findByRole("checkbox", { name: /Prevent sleep while running/ }) as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(screen.getByText("Keep the computer awake while Codex works.")).toBeTruthy();
    await act(async () => { fireEvent.click(box); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.experimentalFeatures.set", { sessionId: "s", enablement: { prevent_idle_sleep: true } });
    expect((screen.getByRole("checkbox", { name: /Prevent sleep while running/ }) as HTMLInputElement).checked).toBe(true);
  });

  it("says when Codex has none, and when it refused a switch", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce({ features: [] });
    render(<LocaleProvider locale="zh-Hans"><ExperimentalFeaturesDialog onClose={() => undefined} sessionId="s" /></LocaleProvider>);
    expect(await screen.findByText("Codex 目前没有测试中的功能。")).toBeTruthy();
    cleanup();
    vi.mocked(callAgentd).mockImplementation(async (method: string) => {
      if (method === "session.experimentalFeatures.set") throw new Error("Codex could not save the features: denied");
      return { features: [sleep] };
    });
    render(<LocaleProvider locale="en"><ExperimentalFeaturesDialog onClose={() => undefined} sessionId="s" /></LocaleProvider>);
    const box = await screen.findByRole("checkbox", { name: /Prevent sleep while running/ });
    await act(async () => { fireEvent.click(box); });
    expect((await screen.findByRole("alert")).textContent).toContain("could not save the features");
    expect((screen.getByRole("checkbox", { name: /Prevent sleep while running/ }) as HTMLInputElement).checked).toBe(false);
  });
});
