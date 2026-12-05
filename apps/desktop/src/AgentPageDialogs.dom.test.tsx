// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AgentOwnSettingsDialog } from "./AgentOwnSettingsDialog";
import { ClaudeSettingsDialog } from "./ClaudeSettingsDialog";
import { ConfigImportDialog } from "./ConfigImportDialog";
import { ExperimentalFeaturesDialog } from "./ExperimentalFeaturesDialog";
import type { AgentMemoryFiles } from "./generated/AgentMemoryFiles";
import type { ClaudeSettings } from "./generated/ClaudeSettings";
import { GrokSettingsDialog } from "./GrokSettingsDialog";
import { ImportSetupDialog } from "./ImportSetupDialog";
import { LocaleProvider } from "./locale";
import { MemoriesDialog } from "./MemoriesDialog";
import { MemoryFilesDialog } from "./MemoryFilesDialog";
import { MuseHealthDialog } from "./MuseHealthDialog";
import { PrivacyDialog } from "./PrivacyDialog";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), callAgentd: api.call }));

// As agent_page/grok.rs words them.
const NOTES = "Grok Build lists its memory notes only for one of its conversations; open one to see or remove them.";
const CLAUDE: ClaudeSettings = {
  keys: [{ key: "showThinkingSummaries", kind: "boolean", description: "Show thinking summaries", defaultValue: false, scopes: ["user", "project", "local"] }],
  values: {},
  sources: [{ scope: "user", values: {} }],
};
const GROK_MEMORY: AgentMemoryFiles = {
  agent: "grok", workspacePath: "/home/u/shop" as never,
  files: [{ kind: "project", path: "/home/u/shop/AGENTS.md" as never, label: "AGENTS.md", exists: true, imported: false }],
  autoMemory: { enabled: true, toggleable: false, status: "on in Grok Build's settings for new conversations" },
  memories: [],
  notesUnavailable: NOTES,
};

let replies: Record<string, unknown>;
beforeEach(() => {
  vi.clearAllMocks();
  replies = {
    "agent.claudeSettings.read": CLAUDE,
    "agent.claudeSettings.set": { settings: CLAUDE, key: "showThinkingSummaries", scope: "user", previousEffective: false, effective: true },
    "agent.grokSettings.read": { keys: [], values: {}, sources: [{ scope: "user", path: "/home/u/.grok/config.toml", applied: true, values: {} }] },
    "agent.experimentalFeatures.read": { features: [] },
    "agent.memories.read": { settings: { enabled: true, useMemories: true, generateMemories: true } },
    "agent.memories.reset": { reset: true },
    "agent.privacy.read": { signedIn: false, codingDataOptedIn: false },
    "agent.memoryFiles.read": GROK_MEMORY,
    "agent.memoryFiles.readFile": { path: "/home/u/shop/AGENTS.md", exists: true, content: "# Shop\n", version: "v1" },
    "agent.import.detect": { items: [] },
    "agent.grokImport.preview": { empty: true, message: "No Claude settings found to import.", items: [], warnings: [], note: "" },
    "agent.museSettings.read": { contributorMode: false, keys: [], values: {} },
    "agent.museMaintenance.read": { version: "1.4.24", note: "Read only." },
  };
  api.call.mockImplementation(async (method: string) => {
    if (method in replies) return replies[method];
    throw new Error(`Unexpected ${method}`);
  });
});
afterEach(cleanup);

const close = () => undefined;
const methods = () => api.call.mock.calls.map(([method]) => method as string);

/**
 * The pages an Agent's own commands open, from its page in Settings → Agent
 * with none of its conversations open (the service's `agent.*` twins): the project chosen there is the folder they read, and
 * what reads none goes to that project's side.
 */
describe("an Agent's own pages, opened from Settings → Agent", () => {
  it("reads and writes Claude Code's settings for the project chosen, never through a conversation", async () => {
    render(<ClaudeSettingsDialog onClose={close} page={{ agent: "claude", workspacePath: "/home/u/shop" }} />);
    await screen.findByText("showThinkingSummaries");
    expect(api.call).toHaveBeenCalledWith("agent.claudeSettings.read", { workspacePath: "/home/u/shop" });
    fireEvent.click(screen.getByRole("checkbox"));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.claudeSettings.set", { workspacePath: "/home/u/shop", key: "showThinkingSummaries", scope: "user", value: true }));
    expect(methods().some((method) => method.startsWith("session."))).toBe(false);
    // Every scope is offered with a project.
    expect(screen.getAllByRole("radio").every((radio) => !(radio as HTMLButtonElement).disabled)).toBe(true);
  });

  it("offers only the person's own file with no project, and says so", async () => {
    render(<ClaudeSettingsDialog onClose={close} page={{ agent: "claude" }} />);
    await screen.findByText("showThinkingSummaries");
    expect(api.call).toHaveBeenCalledWith("agent.claudeSettings.read", {});
    const radio = (name: string) => screen.getByRole("radio", { name }) as HTMLButtonElement;
    expect([radio("User").disabled, radio("Project").disabled, radio("This machine").disabled]).toEqual([false, true, true]);
    expect(screen.getByRole("note").textContent).toBe("No project: only your own ~/.claude/settings.json is read and written here.");
    cleanup();
    render(<GrokSettingsDialog onClose={close} page={{ agent: "grok" }} />);
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.grokSettings.read", {}));
    expect((screen.getByRole("radio", { name: "Project" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("No project: only your own ~/.grok/config.toml is read and written here.")).toBeTruthy();
  });

  it("sends what reads no folder to the chosen project's side, and the folder's reads by their writing", async () => {
    const page = { agent: "codex" as const, workspacePath: "C:\\Users\\u\\shop", serviceId: "service-windows" };
    render(<ExperimentalFeaturesDialog onClose={close} page={page} />);
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.experimentalFeatures.read", { agent: "codex" }, "service-windows"));
    cleanup();
    render(<MemoriesDialog onClose={close} page={page} />);
    await screen.findByRole("checkbox", { name: /Create memories/ });
    expect(api.call).toHaveBeenLastCalledWith("agent.memories.read", { agent: "codex", workspacePath: "C:\\Users\\u\\shop" });
    // No conversation to apply it to: it is said of the conversations to come.
    expect(screen.getByText("Codex saves what it learns, in the conversations started from now on.")).toBeTruthy();
    expect(screen.queryByText(/This also applies to this conversation/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Reset all memories…" }));
    fireEvent.click(screen.getByRole("button", { name: "Reset all memories" }));
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.memories.reset", { agent: "codex", confirm: true }, "service-windows"));
    cleanup();
    render(<ImportSetupDialog onClose={close} page={page} />);
    await waitFor(() => expect(api.call).toHaveBeenLastCalledWith("agent.import.detect", { agent: "codex", workspacePath: "C:\\Users\\u\\shop" }));
    cleanup();
    render(<PrivacyDialog onClose={close} page={{ agent: "grok", workspacePath: "/home/u/shop" }} />);
    await waitFor(() => expect(api.call).toHaveBeenLastCalledWith("agent.privacy.read", { agent: "grok" }));
  });

  it("lists Grok Build's files for the project, and says its notes and its switch are a conversation's", async () => {
    render(<MemoryFilesDialog agentId="grok" agentName="Grok Build" onClose={close} page={{ agent: "grok", workspacePath: "/home/u/shop" }} />);
    await screen.findByText(NOTES);
    expect(api.call).toHaveBeenCalledWith("agent.memoryFiles.read", { agent: "grok", workspacePath: "/home/u/shop" });
    const memory = screen.getByRole("checkbox") as HTMLInputElement;
    expect([memory.checked, memory.disabled]).toEqual([true, true]);
    expect(screen.getByText("Cannot be switched here: on in Grok Build's settings for new conversations.")).toBeTruthy();
    expect(screen.getByText(/Each conversation switches it for itself/)).toBeTruthy();
    // Not "no notes": they are only not listed here.
    expect(screen.queryByText("No notes yet.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /AGENTS\.md/ }));
    await waitFor(() => expect(api.call).toHaveBeenLastCalledWith("agent.memoryFiles.readFile", { agent: "grok", workspacePath: "/home/u/shop", path: "/home/u/shop/AGENTS.md" }));
  });

  it("says in the reader's language why Grok Build's notes are not listed, and why Claude Code's import was refused", async () => {
    render(<LocaleProvider locale="zh-Hans"><MemoryFilesDialog agentId="grok" agentName="Grok Build" onClose={close} page={{ agent: "grok", workspacePath: "/home/u/shop" }} /></LocaleProvider>);
    expect(await screen.findByText("Grok Build 只在它自己的对话里列出记忆笔记；要查看或删除，请打开一段 Grok Build 的对话。")).toBeTruthy();
    expect(screen.getByText("无法在这里切换：在 Grok Build 的设置里已为新对话开启。")).toBeTruthy();
    cleanup();
    api.call.mockImplementation(async (method: string) => { throw new Error(method === "agent.claudeImport.preview" ? "This Claude Code does not offer /import." : `Unexpected ${method}`); });
    render(<LocaleProvider locale="zh-Hans"><ConfigImportDialog agent="claude" agentName="Claude Code" initialSource="codex" onClose={close} page={{ agent: "claude", workspacePath: "/home/u/shop" }} /></LocaleProvider>);
    expect((await screen.findByRole("alert")).textContent).toBe("这个 Claude Code 没有提供 /import。");
    expect(api.call).toHaveBeenCalledWith("agent.claudeImport.preview", { workspacePath: "/home/u/shop", source: "codex" });
  });

  it("previews Grok Build's import, and reads Muse Code's settings and health, with no conversation", async () => {
    render(<ConfigImportDialog agent="grok" agentName="Grok Build" onClose={close} page={{ agent: "grok", workspacePath: "/home/u/shop", serviceId: "service-wsl" }} />);
    await waitFor(() => expect(api.call).toHaveBeenCalledWith("agent.grokImport.preview", {}, "service-wsl"));
    cleanup();
    render(<AgentOwnSettingsDialog agentName="Muse Code" onClose={close} page={{ agent: "muse", workspacePath: "/home/u/shop" }} />);
    await screen.findByRole("checkbox", { name: /Contributor mode/ });
    expect(api.call).toHaveBeenLastCalledWith("agent.museSettings.read", {});
    // How a conversation was started is a conversation's to say.
    expect(screen.queryByRole("note")).toBeNull();
    cleanup();
    render(<MuseHealthDialog onClose={close} page={{ agent: "muse", workspacePath: "/home/u/shop" }} />);
    expect(await screen.findByText("1.4.24")).toBeTruthy();
    expect(api.call).toHaveBeenLastCalledWith("agent.museMaintenance.read", { workspacePath: "/home/u/shop" });
    expect(methods().some((method) => method.startsWith("session."))).toBe(false);
  });

  it("reads once while the page opening it renders again with the same project", async () => {
    const { rerender } = render(<ExperimentalFeaturesDialog onClose={close} page={{ agent: "codex", serviceId: "service-wsl" }} />);
    await screen.findByText("Codex has no features in beta right now.");
    rerender(<ExperimentalFeaturesDialog onClose={close} page={{ agent: "codex", serviceId: "service-wsl" }} />);
    rerender(<ExperimentalFeaturesDialog onClose={close} page={{ agent: "codex", serviceId: "service-wsl" }} />);
    expect(methods().filter((method) => method === "agent.experimentalFeatures.read")).toHaveLength(1);
  });
});
