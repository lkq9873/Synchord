// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ClaudeSettingsDialog } from "./ClaudeSettingsDialog";
import type { ClaudeSettings } from "./generated/ClaudeSettings";
import { LocaleProvider } from "./locale";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), callAgentd: api.call }));

let settings: ClaudeSettings;
beforeEach(() => {
  vi.clearAllMocks();
  settings = {
    keys: [
      { key: "showThinkingSummaries", kind: "boolean", description: "Show thinking summaries", defaultValue: false, scopes: ["user", "project", "local"] },
      { key: "cleanupPeriodDays", kind: "integer", description: "Days transcripts are kept", defaultValue: 30, scopes: ["user", "project", "local"] },
      { key: "effortLevel", kind: "enum", description: "Reasoning effort", choices: ["low", "medium", "high"], scopes: ["user", "project", "local"] },
    ],
    values: { cleanupPeriodDays: 7, effortLevel: "high" },
    sources: [
      { scope: "user", values: { cleanupPeriodDays: 14 } },
      { scope: "project", values: { effortLevel: "high" } },
      { scope: "local", values: { cleanupPeriodDays: 7 } },
    ],
  };
  api.call.mockImplementation(async (method: string, params: { key: string; scope: "user" | "project" | "local"; value: unknown }) => {
    if (method === "session.claudeSettings.read") return settings;
    if (method === "session.claudeSettings.set") {
      const previousEffective = settings.values[params.key];
      settings = { ...settings, sources: settings.sources.map((source) => {
        if (source.scope !== params.scope) return source;
        const values = { ...source.values };
        if (params.value === null) delete values[params.key]; else values[params.key] = params.value as never;
        return { ...source, values };
      }) };
      const effective = ["local", "project", "user"].map((scope) => settings.sources.find((source) => source.scope === scope)?.values[params.key]).find((value) => value !== undefined);
      settings = { ...settings, values: { ...settings.values, [params.key]: effective as never } };
      return { settings, key: params.key, scope: params.scope, previousEffective, effective };
    }
    throw new Error(`Unexpected ${method}`);
  });
});
afterEach(cleanup);

const row = (key: string) => screen.getByText(key).closest("li")!;

it("shows each key with what is in effect and which file says so", async () => {
  render(<ClaudeSettingsDialog onClose={() => undefined} sessionId="s1" />);
  await screen.findByText("cleanupPeriodDays");
  expect(api.call).toHaveBeenCalledWith("session.claudeSettings.read", { sessionId: "s1" });
  expect(row("cleanupPeriodDays").textContent).toContain("In effect: 7 · from this machine's settings");
  expect(row("showThinkingSummaries").textContent).toContain("In effect: off · the default");
  expect(within(row("effortLevel")).getByText("Not set in this file")).toBeTruthy();
  // The user file's own value is what its box holds.
  expect((within(row("cleanupPeriodDays")).getByRole("textbox") as HTMLInputElement).value).toBe("14");
});

it("writes one key to the chosen file and says when another file still wins", async () => {
  render(<ClaudeSettingsDialog onClose={() => undefined} sessionId="s1" />);
  await screen.findByText("cleanupPeriodDays");
  const days = within(row("cleanupPeriodDays")).getByRole("textbox");
  fireEvent.change(days, { target: { value: "2.5" } });
  fireEvent.blur(days);
  expect(within(row("cleanupPeriodDays")).getByRole("alert").textContent).toBe("A whole number.");
  fireEvent.change(days, { target: { value: "21" } });
  fireEvent.keyDown(days, { key: "Enter" });
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.claudeSettings.set", { sessionId: "s1", key: "cleanupPeriodDays", scope: "user", value: 21 }));
  expect((await within(row("cleanupPeriodDays")).findByRole("status")).textContent).toBe("Written, but this machine's settings comes first: 7 stays in effect.");

  fireEvent.click(screen.getByRole("radio", { name: "This machine" }));
  fireEvent.click(within(row("cleanupPeriodDays")).getByRole("button", { name: "Remove from this file" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.claudeSettings.set", { sessionId: "s1", key: "cleanupPeriodDays", scope: "local", value: null }));
  expect((await within(row("cleanupPeriodDays")).findByRole("status")).textContent).toBe("Changed: 7 → 21");

  fireEvent.click(within(row("showThinkingSummaries")).getByRole("checkbox"));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("session.claudeSettings.set", { sessionId: "s1", key: "showThinkingSummaries", scope: "local", value: true }));
});

it("finds a key by name, opened at the one /config named", async () => {
  render(<ClaudeSettingsDialog initialQuery="effort" onClose={() => undefined} sessionId="s1" />);
  await screen.findByText("effortLevel");
  expect(screen.queryByText("cleanupPeriodDays")).toBeNull();
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "" } });
  expect(screen.getByText("cleanupPeriodDays")).toBeTruthy();
});

// Claude Code 2.1.329's attribution and skill listings (the person's picks).
const shaped = () => {
  settings.keys.push(
    { key: "attribution", kind: "object", description: "Attribution for git commits and pull requests.", scopes: ["user", "project", "local"], fields: [
      { key: "commit", kind: "string", description: "Attribution text for git commits, including any trailers. Empty string hides attribution." },
      { key: "pr", kind: "string", description: "Attribution text for pull request descriptions. Empty string hides attribution." },
      { key: "sessionUrl", kind: "boolean", description: "Whether to append the claude.ai session link." },
    ] },
    { key: "skillOverrides", kind: "string_map", description: "Per-skill listing overrides keyed by skill name.", choices: ["on", "name-only", "user-invocable-only", "off"], scopes: ["user", "project", "local"] },
  );
};
const writes = () => api.call.mock.calls.filter(([method]) => method === "session.claudeSettings.set").map(([, params]) => (params as { value: unknown }).value);

it("sets an attribution field by field: an empty text hides it, a switch is not set, on or off", async () => {
  shaped();
  render(<ClaudeSettingsDialog onClose={() => undefined} sessionId="s1" />);
  await screen.findByText("attribution");
  const box = within(row("attribution"));
  expect((box.getByRole("textbox", { name: "commit" }) as HTMLInputElement).disabled).toBe(true);
  // Set and left empty: Claude Code adds no attribution to commits.
  fireEvent.click(box.getByRole("checkbox", { name: "Set commit" }));
  await waitFor(() => expect(writes()).toEqual([{ commit: "" }]));
  await waitFor(() => expect(row("attribution").textContent).toContain('In effect: commit: ""'));
  fireEvent.change(within(row("attribution")).getByRole("combobox"), { target: { value: "false" } });
  await waitFor(() => expect(writes().at(-1)).toEqual({ commit: "", sessionUrl: false }));
  // With no field set the key leaves the file.
  fireEvent.click(within(row("attribution")).getByRole("checkbox", { name: "Set commit" }));
  await waitFor(() => expect(writes().at(-1)).toEqual({ sessionUrl: false }));
  fireEvent.change(within(row("attribution")).getByRole("combobox"), { target: { value: "" } });
  await waitFor(() => expect(writes().at(-1)).toBeNull());
});

it("lists a skill's listing, changes it and takes the last one away with the key", async () => {
  shaped();
  render(<ClaudeSettingsDialog onClose={() => undefined} sessionId="s1" />);
  await screen.findByText("skillOverrides");
  expect(within(row("skillOverrides")).getByText("None in this file.")).toBeTruthy();
  fireEvent.change(within(row("skillOverrides")).getByRole("textbox", { name: "Skill name" }), { target: { value: " deploy " } });
  fireEvent.click(within(row("skillOverrides")).getByRole("button", { name: "Add" }));
  await waitFor(() => expect(writes()).toEqual([{ deploy: "off" }]));
  const listed = await within(row("skillOverrides")).findByRole("combobox", { name: "deploy" });
  fireEvent.change(listed, { target: { value: "name-only" } });
  await waitFor(() => expect(writes().at(-1)).toEqual({ deploy: "name-only" }));
  fireEvent.click(within(row("skillOverrides")).getByRole("button", { name: "Remove deploy" }));
  await waitFor(() => expect(writes().at(-1)).toBeNull());
});

// 2.1.329's Auto mode and sandbox (controls.rs): lists, ports, groups and credential entries.
const controls = () => {
  settings.keys.push(
    { key: "autoMode", kind: "object", description: "Natural-language rules for Claude Code's Auto permission mode. Include $defaults in a list to retain its built-in rules.", scopes: ["user", "local"], fields: [
      { key: "allow", kind: "string_list", description: "Exceptions to the classifier's soft blocks." },
    ] },
    { key: "sandbox", kind: "object", description: "Claude Code's native Bash sandbox. Linux and WSL2 require bubblewrap and socat.", scopes: ["user", "project", "local"], fields: [
      { key: "enabled", kind: "boolean", description: "Enable native Bash sandboxing on supported hosts." },
      { key: "network", kind: "object", description: "Network access and proxy settings for sandboxed commands.", fields: [
        { key: "allowedDomains", kind: "string_list", description: "Allowed domains and IP addresses, with an optional :port." },
        { key: "httpProxyPort", kind: "integer", description: "Local port of an external HTTP proxy that filters sandbox traffic." },
        { key: "tlsTerminate", kind: "object", description: "Enable TLS termination by the sandbox proxy in user settings. An empty object uses an ephemeral certificate authority.", fields: [
          { key: "caCertPath", kind: "string", description: "Path to a custom certificate authority certificate." },
        ] },
      ] },
      { key: "credentials", kind: "object", description: "Protect credential files and environment variables. Claude Code honors mask entries in user settings.", fields: [
        { key: "files", kind: "object_list", description: "File path to hide or mask inside the sandbox.", fields: [
          { key: "path", kind: "string", description: "File path to hide or mask inside the sandbox.", required: true },
          { key: "mode", kind: "enum", description: "Deny access or substitute a placeholder for the credential.", choices: ["deny", "mask"], required: true },
          { key: "injectHosts", kind: "string_list", description: "Hosts where the proxy may substitute the real credential." },
        ] },
      ] },
    ] },
  );
};

it("sets the sandbox's lists, ports and groups, and a list left empty takes its field out", async () => {
  controls();
  render(<ClaudeSettingsDialog onClose={() => undefined} sessionId="s1" />);
  await screen.findByText("sandbox");
  const domains = within(row("network")).getByRole("textbox", { name: "allowedDomains" });
  fireEvent.change(domains, { target: { value: "example.com\n\n api.example.com " } });
  fireEvent.blur(domains);
  await waitFor(() => expect(writes()).toEqual([{ network: { allowedDomains: ["example.com", "api.example.com"] } }]));
  const port = within(row("network")).getByRole("textbox", { name: "httpProxyPort" });
  fireEvent.change(port, { target: { value: "70000" } });
  fireEvent.blur(port);
  expect(within(row("httpProxyPort")).getByRole("alert").textContent).toBe("A whole number from 1 to 65535.");
  expect(writes()).toHaveLength(1);
  fireEvent.change(port, { target: { value: "8080" } });
  fireEvent.keyDown(port, { key: "Enter" });
  await waitFor(() => expect(writes().at(-1)).toEqual({ network: { allowedDomains: ["example.com", "api.example.com"], httpProxyPort: 8080 } }));
  // Set with no field of its own: the proxy's own certificate authority.
  fireEvent.click(within(row("network")).getByRole("checkbox", { name: "Set tlsTerminate" }));
  await waitFor(() => expect(writes().at(-1)).toEqual({ network: { allowedDomains: ["example.com", "api.example.com"], httpProxyPort: 8080, tlsTerminate: {} } }));
  expect(row("sandbox").textContent).toContain('In effect: network: {allowedDomains: ["example.com", "api.example.com"], httpProxyPort: 8080, tlsTerminate: {}}');
  // An emptied list is no list, never one that is empty: the rest keep their places.
  fireEvent.change(within(row("network")).getByRole("textbox", { name: "allowedDomains" }), { target: { value: " " } });
  fireEvent.blur(within(row("network")).getByRole("textbox", { name: "allowedDomains" }));
  await waitFor(() => expect(writes().at(-1)).toEqual({ network: { httpProxyPort: 8080, tlsTerminate: {} } }));
  // The group taken away with all it holds, and with nothing left the key leaves the file.
  fireEvent.click(within(row("sandbox")).getByRole("checkbox", { name: "Set network" }));
  await waitFor(() => expect(writes().at(-1)).toBeNull());
});

it("adds a credential with its required fields, changes it in place and takes it away", async () => {
  controls();
  render(<ClaudeSettingsDialog onClose={() => undefined} sessionId="s1" />);
  await screen.findByText("sandbox");
  const files = () => within(row("files"));
  const add = files().getByRole("button", { name: "Add" }) as HTMLButtonElement;
  expect(add.disabled).toBe(true);
  fireEvent.change(files().getByRole("textbox", { name: "path" }), { target: { value: " ~/.aws/credentials " } });
  fireEvent.change(files().getByRole("combobox", { name: "mode" }), { target: { value: "mask" } });
  fireEvent.click(files().getByRole("button", { name: "Add" }));
  await waitFor(() => expect(writes()).toEqual([{ credentials: { files: [{ path: "~/.aws/credentials", mode: "mask" }] } }]));
  const entry = () => within(screen.getByRole("button", { name: "Remove ~/.aws/credentials" }).closest("li")!);
  // A required field is not emptied.
  const path = entry().getByRole("textbox", { name: "path" });
  fireEvent.change(path, { target: { value: "" } });
  fireEvent.blur(path);
  expect(entry().getByRole("alert").textContent).toBe("This one cannot be left empty.");
  expect(writes()).toHaveLength(1);
  fireEvent.change(entry().getByRole("textbox", { name: "injectHosts" }), { target: { value: "api.example.com" } });
  fireEvent.blur(entry().getByRole("textbox", { name: "injectHosts" }));
  await waitFor(() => expect(writes().at(-1)).toEqual({ credentials: { files: [{ path: "~/.aws/credentials", mode: "mask", injectHosts: ["api.example.com"] }] } }));
  fireEvent.click(screen.getByRole("button", { name: "Remove ~/.aws/credentials" }));
  await waitFor(() => expect(writes().at(-1)).toEqual({ credentials: {} }));
  expect(within(row("files")).queryByRole("button", { name: /^Remove / })).toBeNull();
});

it("finds the sandbox by one of its fields and describes them in the reader's language", async () => {
  controls();
  render(<LocaleProvider locale="zh-Hans"><ClaudeSettingsDialog initialQuery="allowedDomains" onClose={() => undefined} sessionId="s1" /></LocaleProvider>);
  await screen.findByText("sandbox");
  expect(screen.queryByText("autoMode")).toBeNull();
  expect(screen.getByText("允许访问的域名和 IP 地址，可以带 :端口。")).toBeTruthy();
  expect(screen.getByText("Claude Code 自带的 Bash 沙箱。Linux 和 WSL2 上要装 bubblewrap 和 socat。")).toBeTruthy();
});
