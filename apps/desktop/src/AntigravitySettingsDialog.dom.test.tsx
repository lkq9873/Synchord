// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { AntigravitySettingsDialog } from "./AntigravitySettingsDialog";
import type { AgentSettings } from "./generated/AgentSettings";
import { LocaleProvider } from "./locale";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), callAgentd: api.call }));

let settings: AgentSettings;
beforeEach(() => {
  vi.clearAllMocks();
  settings = {
    agent: "antigravity",
    keys: [
      { key: "useAiCredits", kind: "boolean", description: "Use Google One AI credits for model calls once your plan's quota runs out.", writable: true, cliOnly: false, defaultValue: false },
      { key: "artifactReviewMode", kind: "enum", description: "Whether Antigravity pauses for human artifact review before proceeding: asks-for-review always pauses; agent-decides lets Antigravity choose; always-proceed continues without pausing.",
        writable: true, cliOnly: false, choices: ["asks-for-review", "agent-decides", "always-proceed"], defaultValue: "agent-decides" },
      { key: "allowNonWorkspaceAccess", kind: "boolean", description: "Allow access to files outside the workspace.", writable: false, cliOnly: true,
        note: "CLI-only: agy reads allowNonWorkspaceAccess from ~/.gemini/antigravity-cli/settings.json, which the language server never reads. In Synchord, each conversation uses an isolated private project whose Permission mode and /add-dir control file access (overriding config.json's nonWorkspaceFileAccessPolicy)." },
    ],
    values: { artifactReviewMode: "asks-for-review" },
    sources: [{ scope: "server_config", writable: true, values: { artifactReviewMode: "asks-for-review" } }],
    credits: { available: true, balance: 1200, planName: "Ultra" },
  };
  api.call.mockImplementation(async (method: string, params: { key: string; value: unknown }) => {
    if (method === "agent.settings.read") return settings;
    if (method === "agent.settings.set") {
      const previousEffective = settings.values[params.key];
      settings = { ...settings, values: { ...settings.values, [params.key]: params.value as never } };
      return { settings, key: params.key, previousEffective, effective: params.value, verified: true };
    }
    throw new Error(`Unexpected RPC ${method}`);
  });
});
afterEach(cleanup);

// Antigravity's `/config` (its lane's of 2026-11-23): the global settings its language server reads.
it("reads Antigravity's settings on the conversation's side, writes one and says what changed, and shows a CLI-only key without a control", async () => {
  render(<LocaleProvider locale="zh-Hans"><AntigravitySettingsDialog agentName="Antigravity" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  const dialog = await screen.findByRole("dialog", { name: "Antigravity 设置" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.settings.read", { agent: "antigravity", sessionId: "s1" }));
  expect(within(dialog).getByRole("status").textContent).toContain("Google One AI 积分：1200（Ultra）");
  expect(within(dialog).getByText("套餐额度用完后，用 Google One AI 积分继续调用模型。")).toBeTruthy();
  // The CLI's own key: shown with why, no control.
  const cliRow = within(dialog).getByText("allowNonWorkspaceAccess").closest("li")!;
  expect(within(cliRow).getByText("agy 命令行专用")).toBeTruthy();
  expect(within(cliRow).queryByRole("checkbox")).toBeNull();
  // One written and read back.
  fireEvent.click(within(within(dialog).getByText("useAiCredits").closest("li")!).getByRole("checkbox"));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.settings.set", { agent: "antigravity", sessionId: "s1", key: "useAiCredits", value: true }));
  expect(await within(dialog).findByText(/关 → 开|关.*开/)).toBeTruthy();
});

it("says a balance it cannot read in words, never as zero", async () => {
  settings = { ...settings, credits: { available: false, detail: "No Google One AI credits balance is reported for this account tier." } };
  render(<AntigravitySettingsDialog agentName="Antigravity" onClose={vi.fn()} sessionId="s1" />);
  const dialog = await screen.findByRole("dialog", { name: "Antigravity settings" });
  await waitFor(() => expect(within(dialog).getByRole("status").textContent).toBe("Google One AI credits: no balance to show. No Google One AI credits balance is reported for this account tier."));
});

// Its sandbox proxy needs both fields at once: one alone was refused, so it is written whole.
it("writes the sandbox proxy whole once both fields are filled in, and keeps either from being emptied", async () => {
  settings.keys.push({ key: "sandboxProxy", kind: "object", description: "HTTP proxy and CA certificate file used inside Antigravity's terminal sandbox (sandboxProxy.http). Set both address and certFile to enable; clear the setting to disable.",
    writable: true, cliOnly: false, fields: [
      { key: "address", kind: "string", description: "HTTP or HTTPS proxy URL (for example http://127.0.0.1:8080).", required: true },
      { key: "certFile", kind: "string", description: "Path to the PEM CA certificate file trusted inside the terminal sandbox.", required: true },
    ] });
  render(<AntigravitySettingsDialog agentName="Antigravity" onClose={vi.fn()} sessionId="s1" />);
  const proxy = () => within(screen.getByText("sandboxProxy").closest("li")!);
  await screen.findByText("sandboxProxy");
  const write = proxy().getByRole("button", { name: "Write" }) as HTMLButtonElement;
  fireEvent.change(proxy().getByRole("textbox", { name: "address" }), { target: { value: "http://127.0.0.1:8080" } });
  expect(write.disabled).toBe(true);
  fireEvent.change(proxy().getByRole("textbox", { name: "certFile" }), { target: { value: " /etc/ssl/ca.pem " } });
  fireEvent.click(write);
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.settings.set", { agent: "antigravity", sessionId: "s1", key: "sandboxProxy", value: { address: "http://127.0.0.1:8080", certFile: "/etc/ssl/ca.pem" } }));
  const address = await proxy().findByDisplayValue("http://127.0.0.1:8080");
  expect(proxy().queryByRole("checkbox")).toBeNull();
  fireEvent.change(address, { target: { value: "  " } });
  fireEvent.blur(address);
  expect(proxy().getByRole("alert").textContent).toBe("This one cannot be left empty.");
  expect(api.call.mock.calls.filter(([method]) => method === "agent.settings.set")).toHaveLength(1);
});
