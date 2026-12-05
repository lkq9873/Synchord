// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ClaudePurgeDialog, purgeGroups, purgeItems, subfoldersFirst } from "./ClaudePurgeDialog";
import type { ClaudePurgePreview } from "./generated/ClaudePurgePreview";
import { LocaleProvider } from "./locale";

const api = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call }));

// As Claude Code 2.1.329 writes its dry run: a line under each target saying what it is.
const PLAN = `
Purge plan for /home/person/alpha:

  dir:    /home/person/.claude/tasks/550e8400-e29b-41d4-a716-446655440000
           tasks for session 550e8400-e29b-41d4-a716-446655440000
  dir:    /home/person/.claude/file-history/550e8400-e29b-41d4-a716-446655440000
           file edit history for session 550e8400-e29b-41d4-a716-446655440000
  dir:    /home/person/.claude/file-history/6ba7b810-9dad-11d1-80b4-00c04fd430c8
           file edit history for session 6ba7b810-9dad-11d1-80b4-00c04fd430c8
  dir:    /home/person/.claude/projects/-home-person-alpha
           project transcripts (.jsonl) and memory/
  config: projects["/home/person/alpha"]
           project entry in ~/.claude.json (trust, history, MCP servers)
  filter: /home/person/.claude/history.jsonl
           41 prompt(s) typed in this project


Purging deletes data only on this computer, not anything stored by Anthropic.
Dry run: 6 item(s) would be deleted.
`;
const ENDED = [{ sessionId: "s-1", title: "Fix login", workspacePath: "/home/person/alpha" }, { sessionId: "s-2", title: "", workspacePath: "/home/person/alpha" }];
const preview = { workspacePath: "/home/person/alpha", text: PLAN, confirmation: "fingerprint-1", conversations: ENDED } as ClaudePurgePreview;
const SUBFOLDERS = "Claude Code would also purge what was done in this folder's subfolders, and Synchord purges one folder at a time (/home/person/alpha/web, /home/person/alpha/api). Purge each of those folders first, then this one. No local data was deleted.";

beforeEach(() => { vi.clearAllMocks(); });
afterEach(cleanup);

it("reads Claude Code's plan: each target it names, what it says under it, and its count, then says it in kinds of thing", () => {
  const { items, count } = purgeItems(PLAN);
  expect(count).toBe(6);
  expect(items.map((item) => [item.kind, item.note])).toEqual([
    ["dir", "tasks for session 550e8400-e29b-41d4-a716-446655440000"],
    ["dir", "file edit history for session 550e8400-e29b-41d4-a716-446655440000"],
    ["dir", "file edit history for session 6ba7b810-9dad-11d1-80b4-00c04fd430c8"],
    ["dir", "project transcripts (.jsonl) and memory/"],
    ["config", "project entry in ~/.claude.json (trust, history, MCP servers)"],
    ["filter", "41 prompt(s) typed in this project"],
  ]);
  expect(items[4].target).toBe('projects["/home/person/alpha"]');
  // Two conversations' checkpoints and tasks, however many folders hold them.
  expect(purgeGroups(items).map(({ kind, items: of, sessions, prompts }) => ({ kind, items: of.length, sessions, prompts }))).toEqual([
    { kind: "records", items: 1, sessions: undefined, prompts: undefined },
    { kind: "history", items: 3, sessions: 2, prompts: undefined },
    { kind: "prompts", items: 1, sessions: undefined, prompts: 41 },
    { kind: "settings", items: 1, sessions: undefined, prompts: undefined },
  ]);
  // The records are counted by the service (sessionCount): the terminal's conversations too.
  expect(purgeGroups(items, 3)[0]).toMatchObject({ kind: "records", sessions: 3 });
  // A line it says otherwise is read from its path, and what is neither is "other", not dropped.
  expect(purgeGroups([
    { kind: "dir", target: "C:\\Users\\p\\.claude\\file-history\\abc" },
    { kind: "file", target: "/home/p/.claude/debug/def.txt" },
    { kind: "dir", target: "/home/p/.claude/projects/-home-p-alpha" },
    { kind: "dir", target: "/home/p/.claude/something-new", note: "a kind Claude Code adds later" },
    { kind: "dir", target: "/home/p/.claude/connectors/x", note: "files saved from connectors" },
  ]).map(({ kind, items: of, sessions }) => [kind, of.length, sessions])).toEqual([["records", 1, undefined], ["history", 2, 2], ["connectors", 1, undefined], ["other", 1, undefined]]);
  expect(subfoldersFirst(SUBFOLDERS)).toEqual(["/home/person/alpha/web", "/home/person/alpha/api"]);
  expect(subfoldersFirst("Claude Code's purge plan could not be limited to the specified project.")).toEqual([]);
});

it("says the plan in plain words with its paths folded, names the conversations it ends, and purges only once its loss is acknowledged", async () => {
  api.call.mockImplementation(async (method: string) => method === "agent.claudePurge.preview" ? preview
    : { text: "Purged 6 item(s) for /home/person/alpha.\n" });
  const onClose = vi.fn();
  const onPurged = vi.fn();
  render(<ClaudePurgeDialog onClose={onClose} onPurged={onPurged} workspacePath="/home/person/alpha" />);
  expect(screen.getByRole("status").textContent).toBe("Asking Claude Code what it would delete…");
  const groups = await screen.findByRole("list", { name: "What Claude Code would delete" });
  expect(api.call).toHaveBeenCalledWith("agent.claudePurge.preview", { workspacePath: "/home/person/alpha" });
  expect(screen.getByRole("heading").textContent).toBe("Purge Claude Code's local data for alpha?");
  expect(within(groups).getAllByRole("listitem").map((row) => row.textContent)).toEqual([
    "Conversation recordsWhat Claude Code kept of the conversations had in this folder, and its memory of the folder.",
    "File checkpoints and tasksOf 2 conversations: the file versions they go back to when you rewind, their task lists and logs.",
    "Prompts typed here41 prompts, the ones the up arrow brings back in Claude Code.",
    "This folder in its settingsWhether the folder is trusted, its local MCP servers and the tools allowed in it.",
  ]);
  // No path in the plain rows; the paths are under "Full paths", folded.
  expect(groups.textContent).not.toContain("/home/person/.claude");
  const paths = document.querySelector<HTMLDetailsElement>(".claude-purge-paths")!;
  expect(paths.open).toBe(false);
  expect(within(paths).getByText("Full paths (6 items)").tagName).toBe("SUMMARY");
  const plan = within(paths).getByRole("list", { name: "Claude Code's purge plan", hidden: true });
  expect(within(plan).getAllByRole("listitem", { hidden: true }).map((item) => item.querySelector(".claude-purge-kind")?.textContent)).toEqual(["Folder", "Folder", "Folder", "Folder", "Setting", "Lines of"]);
  expect(within(plan).getByText("41 prompt(s) typed in this project")).toBeTruthy();
  // The conversations it ends, a row each; one without a title by its id.
  const ended = screen.getByRole("region", { name: "These Synchord conversations can afterwards only be read, not continued:" });
  expect(within(ended).getAllByRole("listitem").map((row) => row.textContent)).toEqual(["Fix loginalpha", "s-2alpha"]);
  // Not purged until its loss is acknowledged.
  const purge = screen.getByRole("button", { name: "Purge" }) as HTMLButtonElement;
  expect(purge.disabled).toBe(true);
  fireEvent.click(screen.getByRole("checkbox", { name: "I understand that what is purged cannot be recovered." }));
  expect(purge.disabled).toBe(false);
  fireEvent.click(purge);
  await screen.findByText("Claude Code reported:");
  expect(api.call).toHaveBeenCalledWith("agent.claudePurge.run", { workspacePath: "/home/person/alpha", confirmation: "fingerprint-1", confirmed: true });
  expect(api.call.mock.calls.filter(([method]) => method === "agent.claudePurge.run")).toHaveLength(1);
  expect(onPurged).toHaveBeenCalledWith(["s-1", "s-2"]);
  expect(screen.getByRole("heading").textContent).toBe("Claude Code's local data for alpha is purged");
  expect(screen.getByText("Purged 6 item(s) for /home/person/alpha.")).toBeTruthy();
  expect(screen.getByRole("region", { name: "These Synchord conversations can now only be read, not continued:" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Purge" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(onClose).toHaveBeenCalled();
});

it("opens a conversation it would end, closing itself first, and says nothing of conversations where it ends none", async () => {
  api.call.mockResolvedValue(preview);
  const onClose = vi.fn();
  const onOpenConversation = vi.fn();
  render(<ClaudePurgeDialog onClose={onClose} onOpenConversation={onOpenConversation} workspacePath="/home/person/alpha" />);
  fireEvent.click(await screen.findByRole("button", { name: "Fix login" }));
  expect(onClose).toHaveBeenCalled();
  expect(onOpenConversation).toHaveBeenCalledWith("s-1");
  cleanup();

  // An older service says no conversations at all; a newer one an empty list.
  for (const answer of [{ ...preview, conversations: undefined }, { ...preview, conversations: [] }]) {
    api.call.mockResolvedValue(answer);
    render(<ClaudePurgeDialog onClose={vi.fn()} workspacePath="/home/person/alpha" />);
    await screen.findByRole("list", { name: "What Claude Code would delete" });
    expect(document.querySelector(".claude-purge-ended")).toBeNull();
    cleanup();
  }
});

it("says the plain rows and the CLI's prompt line in Chinese, the acknowledgement asked again for a new plan", async () => {
  let shown = 0;
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.claudePurge.preview") { shown += 1; return shown === 1 ? preview : { ...preview, confirmation: "fingerprint-2", conversations: [...ENDED, { sessionId: "s-3", title: "New one", workspacePath: "/home/person/alpha" }] }; }
    throw new Error("remote RPC error -32602: The Claude Code project purge preview changed. Preview it again before deleting local data.");
  });
  render(<LocaleProvider locale="zh-Hans"><ClaudePurgeDialog onClose={vi.fn()} workspacePath="/home/person/alpha" /></LocaleProvider>);
  const groups = await screen.findByRole("list", { name: "Claude Code 将删除的内容" });
  expect(within(groups).getAllByRole("listitem")[2].textContent).toBe("在这里输入过的提示词共 41 条，即在 Claude Code 中按上方向键可调出的历史输入。");
  expect(screen.getByText("在这个项目里输入过的 41 条提示词")).toBeTruthy();
  expect(screen.getByText("详细路径（6 项）")).toBeTruthy();
  expect(screen.getByText("这些 Synchord 对话清理后将只能查看，无法继续：")).toBeTruthy();
  fireEvent.click(screen.getByRole("checkbox", { name: "我了解清理后的数据无法恢复。" }));
  fireEvent.click(screen.getByRole("button", { name: "清理" }));
  // The plan changed after it was shown: read again, shown anew, asked again.
  expect((await screen.findByText("Claude Code 的清理计划在刚才预览后发生了变化。请重新查看下方的新计划后再清理。")).getAttribute("role")).toBe("status");
  expect(screen.getByText("New one")).toBeTruthy();
  expect((screen.getByRole("checkbox", { name: "我了解清理后的数据无法恢复。" }) as HTMLInputElement).checked).toBe(false);
  expect((screen.getByRole("button", { name: "清理" }) as HTMLButtonElement).disabled).toBe(true);
  expect(screen.queryByRole("alert")).toBeNull();
});

it("says a refused purge in the service's words, the plan kept for another try", async () => {
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.claudePurge.preview") return preview;
    throw new Error("Close Claude Code conversations in this project before purging its local data. This Claude Code conversation is open in a terminal (process 42); finish it there before continuing or deleting it here.");
  });
  render(<LocaleProvider locale="zh-Hans"><ClaudePurgeDialog onClose={vi.fn()} workspacePath="/home/person/alpha" /></LocaleProvider>);
  fireEvent.click(await screen.findByRole("checkbox", { name: "我了解清理后的数据无法恢复。" }));
  fireEvent.click(screen.getByRole("button", { name: "清理" }));
  expect((await screen.findByRole("alert")).textContent).toBe("清理本地数据前，请先关闭这个项目中的 Claude Code 对话。这段 Claude Code 对话正开在终端里（进程 42）；先在那边做完，再到这里继续或删除。");
  expect((screen.getByRole("button", { name: "清理" }) as HTMLButtonElement).disabled).toBe(false);
});

it("offers each subfolder Claude Code would also purge as the way on, and reads that folder's plan", async () => {
  api.call.mockImplementation(async (method: string, params: { workspacePath: string }) => {
    if (params.workspacePath === "/home/person/alpha") throw new Error(SUBFOLDERS);
    return { ...preview, workspacePath: params.workspacePath, text: PLAN.replace("Purge plan for /home/person/alpha:", `Purge plan for ${params.workspacePath}:`) };
  });
  render(<ClaudePurgeDialog onClose={vi.fn()} workspacePath="/home/person/alpha" />);
  expect((await screen.findByRole("alert")).textContent).toBe(SUBFOLDERS);
  expect(screen.queryByRole("button", { name: "Purge" })).toBeNull();
  const firsts = screen.getByRole("list", { name: "Folders to purge first" });
  fireEvent.click(within(within(firsts).getAllByRole("listitem")[1]).getByRole("button", { name: "Purge this one…" }));
  await screen.findByRole("list", { name: "What Claude Code would delete" });
  expect(api.call).toHaveBeenLastCalledWith("agent.claudePurge.preview", { workspacePath: "/home/person/alpha/api" });
  expect(screen.getByRole("heading").textContent).toBe("Purge Claude Code's local data for api?");
  expect((screen.getByRole("button", { name: "Purge" }) as HTMLButtonElement).disabled).toBe(true);
});
