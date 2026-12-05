// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { MemoryFileContent } from "./generated/MemoryFileContent";
import type { SessionMemoryFiles } from "./generated/SessionMemoryFiles";
import { LocaleProvider } from "./locale";
import { MemoryFilesDialog } from "./MemoryFilesDialog";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(cleanup);

const FOLDER = "/h/.claude/projects/-w/memory";
const listing = (rest: Partial<SessionMemoryFiles> = {}): SessionMemoryFiles => ({
  sessionId: "s1" as never,
  // In Claude Code's order: what it loaded, then the user's and the
  // project's own it would read once they exist.
  files: [
    { kind: "project", path: "/w/CLAUDE.md" as never, label: "Project instructions", exists: true, imported: false },
    { kind: "other", path: "/w/docs/notes.md" as never, label: "docs/notes.md", exists: true, imported: true },
    { kind: "user", path: "/h/.claude/CLAUDE.md" as never, label: "User instructions", exists: false, imported: false },
  ],
  autoMemory: { enabled: true, toggleable: true, status: "on" },
  memoryFolder: FOLDER as never,
  memories: [
    { name: "MEMORY.md", path: `${FOLDER}/MEMORY.md` as never, index: true },
    { name: "prefers-tabs.md", path: `${FOLDER}/prefers-tabs.md` as never, index: false, description: "The user prefers tabs", noteType: "feedback", modifiedAtUnixMs: 1791092506545 },
  ],
  ...rest,
});
let files: Record<string, MemoryFileContent>;
let current: SessionMemoryFiles;

beforeEach(() => {
  vi.resetAllMocks();
  current = listing();
  files = { "/w/CLAUDE.md": { path: "/w/CLAUDE.md" as never, exists: true, content: "# Project\n", version: "v1" } };
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    const params = raw as { path: string; content: string; expectedVersion: string; enabled: boolean };
    if (method === "session.memoryFiles.read") return current;
    if (method === "session.memoryFiles.readFile") return files[params.path] ?? { path: params.path, exists: false, content: "", version: "absent" };
    if (method === "session.memoryFiles.writeFile") {
      if ((files[params.path]?.version ?? "absent") !== params.expectedVersion) throw new Error("remote RPC error -32009: The file changed since it was opened, so nothing was saved.");
      files[params.path] = { path: params.path as never, exists: true, content: params.content, version: `${params.expectedVersion}+` };
      return files[params.path];
    }
    if (method === "session.memoryFiles.setAutoMemory") {
      current = listing({ autoMemory: { enabled: params.enabled, toggleable: true, status: params.enabled ? "on" : "off" }, ...(params.enabled ? {} : { memories: [], memoryFolder: undefined }) });
      return current;
    }
    throw new Error(`unexpected ${method}`);
  });
});

const open = (locale: "en" | "zh-Hans" = "en") => {
  const onClose = vi.fn();
  render(<LocaleProvider locale={locale}><MemoryFilesDialog agentName="Claude Code" onClose={onClose} sessionId="s1" /></LocaleProvider>);
  return onClose;
};

it("lists the instruction files Claude Code reads, its own kinds first, and the notes its auto memory keeps", async () => {
  open();
  const instructions = within(await screen.findByRole("region", { name: "Instructions" }));
  expect(callAgentd).toHaveBeenCalledWith("session.memoryFiles.read", { sessionId: "s1" });
  const rows = instructions.getAllByRole("button").map((row) => row.textContent);
  expect(rows).toEqual([
    "Yours, in every workspaceNot created yet/h/.claude/CLAUDE.md",
    "This workspace, shared/w/CLAUDE.md",
    "docs/notes.mdImported/w/docs/notes.md",
  ]);
  const memory = within(screen.getByRole("region", { name: "Auto memory" }));
  expect(memory.getByRole<HTMLInputElement>("checkbox", { name: /Auto memory/ }).checked).toBe(true);
  expect(memory.getByRole("button", { name: /MEMORY\.md/ }).textContent).toContain("The index, read at every start");
  const note = memory.getByRole("button", { name: /prefers-tabs\.md/ });
  expect(note.textContent).toContain("Feedback");
  expect(note.textContent).toContain("The user prefers tabs");
  expect(memory.getByText(FOLDER)).toBeTruthy();
});

it("opens a file in place, saves only an edit, and never overwrites a change made meanwhile", async () => {
  open();
  fireEvent.click(await screen.findByRole("button", { name: /This workspace, shared/ }));
  const editor = await screen.findByRole<HTMLTextAreaElement>("textbox", { name: "Contents of This workspace, shared" });
  expect(callAgentd).toHaveBeenCalledWith("session.memoryFiles.readFile", { sessionId: "s1", path: "/w/CLAUDE.md" });
  expect(editor.value).toBe("# Project\n");
  const save = screen.getByRole<HTMLButtonElement>("button", { name: "Save" });
  expect(save.disabled).toBe(true);
  fireEvent.change(editor, { target: { value: "# Project\nUse tabs.\n" } });
  fireEvent.click(save);
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.memoryFiles.writeFile", {
    sessionId: "s1", path: "/w/CLAUDE.md", content: "# Project\nUse tabs.\n", expectedVersion: "v1",
  }));
  expect(await screen.findByRole("status")).toBeTruthy();
  expect(screen.getByRole("status").textContent).toBe("Saved.");
  // Claude Code's own memory writes it meanwhile.
  files["/w/CLAUDE.md"] = { path: "/w/CLAUDE.md" as never, exists: true, content: "# Agent's\n", version: "v9" };
  fireEvent.change(editor, { target: { value: "# Mine\n" } });
  fireEvent.click(save);
  expect((await screen.findByRole("alert")).textContent).toContain("The file changed since you opened it, so nothing was saved.");
  expect(files["/w/CLAUDE.md"].content).toBe("# Agent's\n");
  fireEvent.click(screen.getByRole("button", { name: "Reload" }));
  await waitFor(() => expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Contents of This workspace, shared" }).value).toBe("# Agent's\n"));
  expect(screen.queryByRole("alert")).toBeNull();
});

it("creates a file not written yet, and asks before an edit is discarded", async () => {
  const onClose = open();
  fireEvent.click(await screen.findByRole("button", { name: /Yours, in every workspace/ }));
  expect(await screen.findByText("This file does not exist yet; saving creates it.")).toBeTruthy();
  const editor = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Contents of Yours, in every workspace" });
  fireEvent.change(editor, { target: { value: "Be brief.\n" } });
  // Escape asks first, and keeps the edit when told to.
  fireEvent.keyDown(document, { key: "Escape" });
  expect(onClose).not.toHaveBeenCalled();
  fireEvent.click(within(screen.getByRole("alertdialog", { name: "Discard your changes?" })).getByRole("button", { name: "Keep editing" }));
  expect(editor.value).toBe("Be brief.\n");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.memoryFiles.writeFile", expect.objectContaining({ path: "/h/.claude/CLAUDE.md", expectedVersion: "absent" })));
  fireEvent.change(editor, { target: { value: "Be brief.\nAnd kind.\n" } });
  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  fireEvent.click(within(screen.getByRole("alertdialog", { name: "Discard your changes?" })).getByRole("button", { name: "Discard" }));
  // Back on the list, read again: saving created the file.
  expect(await screen.findByRole("region", { name: "Instructions" })).toBeTruthy();
  expect(vi.mocked(callAgentd).mock.calls.filter(([method]) => method === "session.memoryFiles.read")).toHaveLength(2);
  expect(files["/h/.claude/CLAUDE.md"].content).toBe("Be brief.\n");
});

it("switches auto memory, and says when another setting decides it", async () => {
  open();
  const memory = within(await screen.findByRole("region", { name: "Auto memory" }));
  fireEvent.click(memory.getByRole("checkbox", { name: /Auto memory/ }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.memoryFiles.setAutoMemory", { sessionId: "s1", enabled: false }));
  await waitFor(() => expect(memory.getByRole<HTMLInputElement>("checkbox", { name: /Auto memory/ }).checked).toBe(false));
  expect(memory.queryByText("prefers-tabs.md")).toBeNull();
  cleanup();
  current = listing({ autoMemory: { enabled: false, toggleable: false, status: "off, set by shared project settings" }, memories: [], memoryFolder: undefined });
  open("zh-Hans");
  const overruled = within(await screen.findByRole("region", { name: "自动记忆" }));
  expect(overruled.getByRole<HTMLInputElement>("checkbox", { name: /自动记忆/ }).disabled).toBe(true);
  expect(overruled.getByRole("note").textContent).toBe("无法在这里切换：off, set by shared project settings。");
});

it("says why the files could not be listed", async () => {
  vi.mocked(callAgentd).mockRejectedValue(new Error("remote RPC error -32001: Live conversation not found; open it first."));
  open("zh-Hans");
  expect((await screen.findByRole("alert")).textContent).toBe("无法列出文件：找不到运行中的对话，请先打开它。");
});

it("is Grok Build's memory for a Grok conversation: its words, its notes' scopes, and why it cannot be switched", async () => {
  current = listing({
    files: [
      { kind: "user", path: "/h/.grok/AGENTS.md" as never, label: "AGENTS.md", exists: false, imported: false },
      { kind: "project", path: "/w/AGENTS.md" as never, label: "AGENTS.md", exists: true, imported: false },
    ],
    autoMemory: {
      enabled: false,
      toggleable: false,
      status: "experimental and off; [memory] enabled = true in ~/.grok/config.toml turns it on for new conversations",
    },
    memoryFolder: undefined,
    memories: [],
  });
  render(<LocaleProvider locale="zh-Hans"><MemoryFilesDialog agentId="grok" agentName="Grok Build" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  expect(await screen.findByText(/Grok Build 在这个工作区读的说明/)).toBeTruthy();
  const memory = screen.getByRole("region", { name: "记忆" });
  expect((within(memory).getByRole("checkbox") as HTMLInputElement).disabled).toBe(true);
  expect(within(memory).getByRole("note").textContent).toBe("无法在这里切换：这是实验功能，目前关闭；在 ~/.grok/config.toml 里写入 [memory] enabled = true，之后的新对话就会开启。");
  expect(screen.queryByText(/Claude Code/)).toBeNull();

  // On, its notes say whose they are.
  cleanup();
  current = listing({
    autoMemory: { enabled: true, toggleable: true, status: "on for this conversation" },
    memoryFolder: undefined,
    memories: [{ name: "MEMORY.md", path: "/h/.grok/memory/MEMORY.md" as never, index: false, noteType: "global" }],
  });
  render(<LocaleProvider locale="en"><MemoryFilesDialog agentId="grok" agentName="Grok Build" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  const notes = await screen.findByRole("region", { name: "Memory" });
  expect(within(notes).getByText("Every workspace")).toBeTruthy();
});

it("forgets one of Grok Build's notes, never its MEMORY.md, and says what its memory does while on", async () => {
  current = listing({
    files: [],
    autoMemory: { enabled: true, toggleable: true, status: "on for this conversation; capture on; dream off" },
    memoryFolder: undefined,
    memories: [
      { name: "MEMORY.md", path: "/h/.grok/memory-v2/global/MEMORY.md" as never, index: false, noteType: "global" },
      { name: "prefers short replies", path: "inbox/synchord-1795400000000" as never, index: false, noteType: "global" },
    ],
  });
  vi.mocked(callAgentd).mockImplementation(async (method, raw) => {
    if (method === "session.memoryFiles.deleteNote") {
      const { path } = raw as { path: string };
      current = { ...current, memories: current.memories.filter((entry) => entry.path !== path) };
    }
    return current;
  });
  render(<LocaleProvider locale="zh-Hans"><MemoryFilesDialog agentId="grok" agentName="Grok Build" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  expect((await screen.findByText("这段对话已开启；边做边记：开；空闲时整理：关")).getAttribute("role")).toBe("status");
  expect(screen.queryByRole("button", { name: "忘掉 MEMORY.md" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "忘掉 prefers short replies" }));
  await waitFor(() => expect(callAgentd).toHaveBeenCalledWith("session.memoryFiles.deleteNote", { sessionId: "s1", path: "inbox/synchord-1795400000000" }));
  await waitFor(() => expect(screen.queryByText("prefers short replies")).toBeNull());
  expect(screen.getByText("MEMORY.md")).toBeTruthy();
});

it("offers Claude Code's notes no forgetting: they are edited", async () => {
  render(<MemoryFilesDialog agentId="claude" agentName="Claude Code" onClose={vi.fn()} sessionId="s1" />);
  await screen.findByText("prefers-tabs.md");
  expect(screen.queryByRole("button", { name: /^Forget/ })).toBeNull();
});

// Muse Code's AGENTS.md files (its round of 2026-11-23): no auto memory to switch, and said why.
it("lists the AGENTS.md files Muse Code reads and says it keeps no auto memory, with nothing to switch", async () => {
  const status = "Muse Code keeps no auto memory, and it does not report which instruction files it loaded: this lists the AGENTS.md locations Muse Code 1.4.24 was measured to read.";
  current = listing({
    files: [{ kind: "user", path: "/h/.config/muse/AGENTS.md" as never, label: "User instructions", exists: true, imported: false }],
    autoMemory: { enabled: false, toggleable: false, status }, memories: [], memoryFolder: undefined,
  });
  render(<LocaleProvider locale="en"><MemoryFilesDialog agentId="muse" agentName="Muse Code" onClose={vi.fn()} sessionId="s1" /></LocaleProvider>);
  expect(await screen.findByText("Yours, in every workspace")).toBeTruthy();
  expect(screen.getByRole("note").textContent).toBe(status);
  expect(screen.queryByRole("checkbox")).toBeNull();
});

// Review round 14's F5: Muse Code reads another Agent's personal rules as the person's until its own exists.
it("says whose personal rules Muse Code reads while its own AGENTS.md is not written", async () => {
  current = listing({ foreignUserRulesNote: "Muse Code has no AGENTS.md of its own yet, so it is reading Claude Code's personal rules (/h/.claude/CLAUDE.md) as yours. Creating your AGENTS.md replaces them: Muse Code will read yours alone and no longer read that file." });
  open("zh-Hans");
  expect(await screen.findByText("Muse Code 还没有自己的 AGENTS.md，目前直接读取 Claude Code 的个人规则（/h/.claude/CLAUDE.md）。创建你自己的 AGENTS.md 后，Muse Code 将只读你这份，不再读取原文件。")).toBeTruthy();
});
