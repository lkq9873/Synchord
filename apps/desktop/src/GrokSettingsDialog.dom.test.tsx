// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { GrokSettingKey } from "./generated/GrokSettingKey";
import type { GrokSettings } from "./generated/GrokSettings";
import { GrokSettingsDialog } from "./GrokSettingsDialog";
import { LocaleProvider } from "./locale";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), callAgentd: api.call }));

// As acp_session/grok_settings.rs serves them (Grok Build 1.0.89).
const TAKES_EFFECT = "Read from the user config.toml when the Grok agent process starts. A running agent does not pick up a change. A project .grok/config.toml copy is stored and shown, and Grok Build 1.0.89 does not apply it.";
const key = (name: string, kind: string, description: string, extra: Partial<GrokSettingKey> = {}): GrokSettingKey =>
  ({ key: name, kind, description, scopes: ["user", "project"], takesEffect: TAKES_EFFECT, projectApplies: false, ...extra });

let settings: GrokSettings;
beforeEach(() => {
  vi.clearAllMocks();
  const keys = [
    key("features.telemetry", "enum", "Product telemetry mode.", { choices: ["true", "false", "session_metrics", "off"] }),
    key("compat.claude.rules", "boolean", "Read Claude Code's rules.", { defaultValue: true }),
    key("compat.cursor.mcps", "boolean", "Read Cursor mcp.json.", { defaultValue: true }),
    key("session.auto_compact_threshold_percent", "integer", "Auto-compact when context usage reaches this percent of the window (0–100).", { defaultValue: 85 }),
    key("session.load_envrc", "boolean", "Inject .envrc variables into bash."),
  ];
  const user = { "features.telemetry": true };
  const project = { "compat.cursor.mcps": false };
  settings = {
    keys,
    values: { "features.telemetry": true, "compat.claude.rules": true, "compat.cursor.mcps": true, "session.auto_compact_threshold_percent": 85 },
    sources: [
      { scope: "user", path: "/home/u/.grok/config.toml", applied: true, values: user },
      { scope: "project", path: "/home/u/alpha/.grok/config.toml", applied: false, values: project },
    ],
    note: "Grok Build 1.0.89 reads these keys from the user config.toml when the agent process starts. A running agent does not pick up a rewrite; the next agent process does. A copy in the project .grok/config.toml is stored and shown on this page, and that version does not apply it. Measured over ACP (grok agent stdio) in an isolated home, with no model: features.feedback stayed at the value from process start across a later session/new; a project-only compat.claude.skills = false left the Claude skill enabled; a user compat.claude.rules = false disabled the rule. grok inspect --json reports compatibility through externalCompat.cells (source config or default) and does not echo these keys. workflows.runtime, session.auto_compact_threshold_percent and session.load_envrc did not appear on that session/new log. Setting compat.codex.skills and compat.codex.hooks did not add inspect cells. Inspect also lists a sessions surface for Claude, Cursor and Codex that this page does not write.",
  };
  api.call.mockImplementation(async (method: string, params: { key: string; scope: "user" | "project"; value: unknown }) => {
    if (method === "session.grokSettings.read") return settings;
    if (method === "session.grokSettings.set") {
      const previousEffective = settings.values[params.key];
      const sources = settings.sources.map((source) => {
        if (source.scope !== params.scope) return source;
        const values = { ...source.values };
        if (params.value === null) delete values[params.key]; else values[params.key] = params.value as never;
        return { ...source, values };
      });
      const entry = settings.keys.find((each) => each.key === params.key)!;
      const fromUser = sources[0].values[params.key];
      const effective = fromUser ?? entry.defaultValue;
      const values = { ...settings.values };
      if (effective === undefined) delete values[params.key]; else values[params.key] = effective;
      settings = { ...settings, sources, values };
      return { settings, key: params.key, scope: params.scope, previousEffective, effective, readBack: params.value ?? undefined };
    }
    throw new Error(`Unexpected ${method}`);
  });
});
afterEach(cleanup);

const row = (name: string) => screen.getByText(name).closest("li")!;

it("lists whether Grok Build reads other Agents' files first, each key with what is in effect and which file says so", async () => {
  render(<GrokSettingsDialog onClose={() => undefined} sessionId="g1" />);
  const dialog = await screen.findByRole("dialog", { name: "Grok Build settings" });
  await screen.findByText("compat.claude.rules");
  expect(api.call).toHaveBeenCalledWith("session.grokSettings.read", { sessionId: "g1" });
  const headings = within(dialog).getAllByRole("heading", { level: 3 }).map((heading) => heading.textContent);
  expect(headings).toEqual(["Other Agents' files", "Conversations and workflows", "Features"]);
  expect(within(dialog).getByText("/home/u/.grok/config.toml · every folder")).toBeTruthy();
  // Said once, not on every row: each key takes effect when Grok Build starts.
  expect(within(dialog).getAllByText(TAKES_EFFECT)).toHaveLength(1);
  expect(row("compat.claude.rules").textContent).toContain("In effect: on · the default");
  expect(row("features.telemetry").textContent).toContain("In effect: on · from the user file");
  expect(row("session.load_envrc").textContent).toContain("In effect: Grok Build's default");
  // This folder's copy is kept and shown, and said not to hold.
  expect(row("compat.cursor.mcps").textContent).toContain("This folder's file says off; Grok Build does not apply it.");
  expect((within(row("compat.cursor.mcps")).getByRole("checkbox") as HTMLInputElement).checked).toBe(true);
  // The file's bare boolean among a choice's words.
  expect((within(row("features.telemetry")).getByRole("combobox") as HTMLSelectElement).value).toBe("true");
});

it("writes one key to the user file and says Grok Build reads it at its next start", async () => {
  render(<GrokSettingsDialog onClose={() => undefined} sessionId="g1" />);
  await screen.findByText("compat.claude.rules");
  fireEvent.click(within(row("compat.claude.rules")).getByRole("checkbox"));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.grokSettings.set", { sessionId: "g1", key: "compat.claude.rules", scope: "user", value: false }));
  expect((await within(row("compat.claude.rules")).findByRole("status")).textContent).toBe("Changed: on → off. Grok Build reads it the next time it starts.");
  expect(row("compat.claude.rules").textContent).toContain("In effect: off · from the user file");

  fireEvent.change(within(row("features.telemetry")).getByRole("combobox"), { target: { value: "session_metrics" } });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.grokSettings.set", { sessionId: "g1", key: "features.telemetry", scope: "user", value: "session_metrics" }));

  // A whole number from 0 to 100, as the service takes; nothing else is sent.
  const percent = within(row("session.auto_compact_threshold_percent")).getByRole("textbox");
  fireEvent.change(percent, { target: { value: "150" } });
  fireEvent.blur(percent);
  expect(within(row("session.auto_compact_threshold_percent")).getByRole("alert").textContent).toBe("A whole number from 0 to 100.");
  expect(api.call.mock.calls.filter(([, params]) => params?.key === "session.auto_compact_threshold_percent")).toHaveLength(0);
  fireEvent.change(percent, { target: { value: "70" } });
  fireEvent.keyDown(percent, { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.grokSettings.set", { sessionId: "g1", key: "session.auto_compact_threshold_percent", scope: "user", value: 70 }));

  fireEvent.click(within(row("compat.claude.rules")).getByRole("button", { name: "Remove from this file" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.grokSettings.set", { sessionId: "g1", key: "compat.claude.rules", scope: "user", value: null }));
  expect((await within(row("compat.claude.rules")).findByRole("status")).textContent).toBe("Changed: off → on. Grok Build reads it the next time it starts.");
});

it("says a value written to this folder's file is kept but does not hold", async () => {
  render(<GrokSettingsDialog onClose={() => undefined} sessionId="g1" />);
  await screen.findByText("compat.claude.rules");
  fireEvent.click(screen.getByRole("radio", { name: "Project" }));
  expect(screen.getByText("/home/u/alpha/.grok/config.toml · this folder only")).toBeTruthy();
  expect(screen.getByRole("note").textContent).toBe("Grok Build does not apply this file: what is written here is kept and shown, and the user file's value stays in effect.");
  // This folder's own value is what its box holds.
  expect((within(row("compat.cursor.mcps")).getByRole("checkbox") as HTMLInputElement).checked).toBe(false);
  fireEvent.click(within(row("compat.claude.rules")).getByRole("checkbox"));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.grokSettings.set", { sessionId: "g1", key: "compat.claude.rules", scope: "project", value: false }));
  expect((await within(row("compat.claude.rules")).findByRole("status")).textContent).toBe("Written to this folder's file. Grok Build does not apply it, so on stays in effect.");
});

it("finds a key by its words in the reader's language, and says a broken file's refusal in them", async () => {
  render(<LocaleProvider locale="zh-Hans"><GrokSettingsDialog onClose={() => undefined} sessionId="g1" /></LocaleProvider>);
  const dialog = await screen.findByRole("dialog", { name: "Grok Build 设置" });
  await within(dialog).findByText("compat.claude.rules");
  expect(within(dialog).getByText("读取 Claude Code 的规则。")).toBeTruthy();
  expect(within(dialog).getByText("实测说明")).toBeTruthy();
  fireEvent.change(within(dialog).getByRole("searchbox"), { target: { value: "规则" } });
  expect(within(dialog).queryByText("compat.cursor.mcps")).toBeNull();
  expect(within(dialog).getByText("compat.claude.rules")).toBeTruthy();
  expect(within(dialog).getAllByRole("heading", { level: 3 }).map((heading) => heading.textContent)).toEqual(["其他 Agent 的文件"]);
  cleanup();

  api.call.mockRejectedValueOnce(new Error("remote RPC error -32000: /home/u/.grok/config.toml is not valid TOML: expected `=`"));
  render(<LocaleProvider locale="zh-Hans"><GrokSettingsDialog onClose={() => undefined} sessionId="g1" /></LocaleProvider>);
  expect((await screen.findByRole("alert")).textContent).toBe("读不到设置：/home/u/.grok/config.toml 不是有效的 TOML：expected `=`");
});
