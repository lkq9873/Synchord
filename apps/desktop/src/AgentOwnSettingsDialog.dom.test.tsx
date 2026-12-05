// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { AgentOwnSettingsDialog } from "./AgentOwnSettingsDialog";
import { museContributorNote, museRunsAsContributor } from "./agentTransports";
import type { SessionAgentSettings } from "./generated/SessionAgentSettings";
import type { SessionConfigOption } from "./generated/SessionConfigOption";
import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(cleanup);

let current: SessionAgentSettings;
beforeEach(() => {
  vi.resetAllMocks();
  current = { contributorMode: true };
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    const params = raw as { contributorMode: boolean };
    if (method === "session.agentSettings.read") return current;
    if (method === "session.agentSettings.set") {
      current = { contributorMode: params.contributorMode };
      return current;
    }
    throw new Error(`unexpected ${method}`);
  });
});

it("shows Muse's contributor mode as Muse holds it and switches it there", async () => {
  const onRead = vi.fn();
  render(<LocaleProvider locale="zh-Hans"><AgentOwnSettingsDialog agentName="Muse Code" onClose={vi.fn()} onRead={onRead} sessionId="s1" /></LocaleProvider>);
  // Muse's own name for it, in every language, as the reasoning tiers are.
  const box = await screen.findByRole<HTMLInputElement>("checkbox", { name: /Contributor mode/ });
  expect(box.checked).toBe(true);
  expect(screen.getByRole("heading").textContent).toBe("Muse Code 设置");
  expect(screen.getByText(/可能会被用于改进产品/)).toBeTruthy();
  expect(onRead).toHaveBeenCalledWith({ contributorMode: true });
  fireEvent.click(box);
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.agentSettings.set", { sessionId: "s1", contributorMode: false }));
  await waitFor(() => expect(box.checked).toBe(false));
  expect(onRead).toHaveBeenLastCalledWith({ contributorMode: false });
});

it("says when this Muse has no contributor mode, and why a change was refused", async () => {
  current = {};
  const { unmount } = render(<LocaleProvider locale="en"><AgentOwnSettingsDialog agentName="Muse Code" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  expect(await screen.findByText("This version of Muse Code has no contributor mode.")).toBeTruthy();
  expect(screen.queryByRole("checkbox")).toBeNull();
  unmount();
  current = { contributorMode: false };
  vi.mocked(callAgentd).mockImplementation(async (method) => {
    if (method === "session.agentSettings.read") return current;
    throw new Error("remote RPC error -32000: Muse Code did not change its settings: locked");
  });
  render(<LocaleProvider locale="en"><AgentOwnSettingsDialog agentName="Muse Code" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  fireEvent.click(await screen.findByRole("checkbox", { name: /Contributor mode/ }));
  expect((await screen.findByRole("alert")).textContent).toContain("Not changed: Muse Code did not change its settings: locked");
});

it("names the Contributor version beside a Muse model only while the mode is on", () => {
  const model = (value: string) => [{ id: "model", currentValue: value } as SessionConfigOption];
  expect(museContributorNote("muse", true, model("muse-wonder-1.0"), "贡献者")).toBe("贡献者");
  expect(museContributorNote("muse", false, model("muse-wonder-1.0"), "贡献者")).toBeUndefined();
  expect(museContributorNote("muse", undefined, model("muse-wonder-1.0"), "贡献者")).toBeUndefined();
  // Chosen outright, its own name says so already.
  expect(museContributorNote("muse", true, model("muse-spark-1.2-contributor"), "贡献者")).toBeUndefined();
  expect(museContributorNote("codex", true, model("gpt-6"), "贡献者")).toBeUndefined();
});

it("says a conversation started on a chosen model keeps its kind whatever Muse's setting says", async () => {
  // Muse Wonder chosen without Contributor, Muse's own setting on.
  current = { contributorMode: true, conversationContributorMode: false };
  const onRead = vi.fn();
  render(<LocaleProvider locale="zh-Hans"><AgentOwnSettingsDialog agentName="Muse Code" onClose={vi.fn()} onRead={onRead} sessionId="s1" /></LocaleProvider>);
  const box = await screen.findByRole<HTMLInputElement>("checkbox", { name: /Contributor mode/ });
  expect(box.checked).toBe(true);
  expect(screen.getByRole("note").textContent).toBe("这段对话开始时关闭了 Contributor，不受此设置影响。");
  expect(onRead).toHaveBeenCalledWith({ contributorMode: true, conversationContributorMode: false });
  // So its model is not named Contributor beside it.
  const model = [{ id: "model", currentValue: "muse-wonder-1.0" } as SessionConfigOption];
  expect(museContributorNote("muse", museRunsAsContributor(current), model, "贡献者")).toBeUndefined();
  // Left to Muse (an older Muse, or its default model), the setting decides.
  expect(museRunsAsContributor({ contributorMode: true })).toBe(true);
  expect(museRunsAsContributor({ contributorMode: false, conversationContributorMode: true })).toBe(true);
});

// Muse Code's settings in full (its round of 2026-11-23): every key its schema names, written by name.
it("lists Muse's other settings and writes each by its own name, a key Muse will not take shown with its reason", async () => {
  current = {
    contributorMode: false,
    keys: [
      { key: "contributor_mode_enabled", kind: "boolean", writable: true, hidden: true },
      { key: "model", kind: "string", writable: false, note: "Muse Code 1.4.24 does not accept this key through its settings service; choose it per conversation or in Muse's own terminal.", hidden: false },
      { key: "tools.web_fetch.enabled", kind: "boolean", writable: true, hidden: false },
      { key: "tools.web_search.mode", kind: "string", writable: true, choices: ["off", "cached", "live"], hidden: false },
      { key: "run.system_prompt_append", kind: "string", writable: true, hidden: false },
    ],
    values: { "tools.web_fetch.enabled": true, "tools.web_search.mode": "cached" },
  };
  const writes: unknown[] = [];
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    if (method === "session.agentSettings.read") return current;
    if (method === "session.agentSettings.setKey") {
      const params = raw as { key: string; value: unknown };
      writes.push(params);
      current = { ...current, values: { ...current.values, [params.key]: params.value as never } };
      return current;
    }
    throw new Error(`unexpected ${method}`);
  });
  render(<LocaleProvider locale="en"><AgentOwnSettingsDialog agentName="Muse Code" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  const fetch = await screen.findByRole<HTMLSelectElement>("combobox", { name: /Fetching web pages/ });
  expect(fetch.value).toBe("on");
  // Contributor mode keeps its own switch above; it is not listed twice.
  expect(screen.queryByText("contributor_mode_enabled")).toBeNull();
  const model = screen.getByRole<HTMLInputElement>("textbox", { name: /Default model/ });
  expect(model.disabled).toBe(true);
  expect(screen.getByText(/does not accept this key through its settings service/)).toBeTruthy();
  fireEvent.change(fetch, { target: { value: "off" } });
  await waitFor(() => expect(writes).toEqual([{ sessionId: "s1", key: "tools.web_fetch.enabled", value: false }]));
  fireEvent.change(screen.getByRole("combobox", { name: /Web search/ }), { target: { value: "" } });
  await waitFor(() => expect(writes).toContainEqual({ sessionId: "s1", key: "tools.web_search.mode", value: null }));
  const append = screen.getByRole<HTMLInputElement>("textbox", { name: /Added to the system prompt/ });
  fireEvent.change(append, { target: { value: "Answer briefly." } });
  fireEvent.click(screen.getByRole("button", { name: "Save: Added to the system prompt" }));
  await waitFor(() => expect(writes).toContainEqual({ sessionId: "s1", key: "run.system_prompt_append", value: "Answer briefly." }));
});
