// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { DurableProject } from "./generated/DurableProject";
import { LocaleProvider } from "./locale";
import { ProjectDialog } from "./ProjectDialog";

const api = vi.hoisted(() => ({ call: vi.fn(), pick: vi.fn() }));
vi.mock("./rpc", () => ({ callAgentd: api.call, pickWorkspacePath: api.pick }));

const project: DurableProject = { workspaceRoot: "root-a", workspacePath: "/home/person/synchord", lastOpenedAtUnixMs: 1, name: "Synchord", folders: ["/home/person/synchord", "/home/person/docs"] };

beforeEach(() => { vi.clearAllMocks(); });
afterEach(cleanup);

function open(props: Partial<Parameters<typeof ProjectDialog>[0]> = {}) {
  const onSaved = vi.fn();
  const onClose = vi.fn();
  render(<ProjectDialog distro="Ubuntu" onClose={onClose} onSaved={onSaved} project={project} {...props} />);
  return { onClose, onSaved, folders: () => within(screen.getByRole("list", { name: "Folders" })).getAllByRole("listitem").map((item) => item.textContent) };
}

// A project with several folders, as Codex's desktop
// app has. The first is the project's own; the others come and go.
/** The service's answers: WSL's folders where asked for them, else the project as saved. */
function answers() {
  api.call.mockImplementation(async (method: string, params: { name?: string; folders?: string[]; path?: string }) => method === "folder.list"
    ? { path: params.path, parent: params.path!.replace(/\/[^/]+$/, "") || "/", truncated: false,
      folders: params.path === "/home/person" ? ["docs", "synchord", "tools"].map((name) => ({ name, path: `/home/person/${name}`, hidden: false })) : [] }
    : { project: { ...project, name: params.name, folders: params.folders } });
}

/** A WSL folder chosen in the dialog's own browser, from where the project is. */
async function chooseInBrowser(name: string) {
  fireEvent.click(screen.getByRole("button", { name: "Add folder…" }));
  fireEvent.click(await screen.findByRole("button", { name }));
  await screen.findByText("No folders here.");
  fireEvent.click(screen.getByRole("button", { name: "Use this folder" }));
}

it("opens Claude Code's purge of the folder where Claude Code is installed, and offers none elsewhere", () => {
  answers();
  const onPurgeClaude = vi.fn();
  open({ onPurgeClaude });
  const section = screen.getByRole("region", { name: "Claude Code's local data" });
  fireEvent.click(within(section).getByRole("button", { name: "Purge…" }));
  expect(onPurgeClaude).toHaveBeenCalledTimes(1);
  cleanup();
  open();
  expect(screen.queryByRole("region", { name: "Claude Code's local data" })).toBeNull();
});

it("shows the name, the folder conversations start in and the others, and saves what was changed", async () => {
  answers();
  const { onSaved, folders } = open();
  expect((screen.getByRole("textbox", { name: "Name" }) as HTMLInputElement).value).toBe("Synchord");
  expect(folders()).toEqual(["synchordconversations start here/home/person/synchord", "docs/home/person/docs"]);
  // The first folder is what the project is: nothing takes it out.
  expect(screen.queryByRole("button", { name: /Take synchord out/ })).toBeNull();

  await chooseInBrowser("tools");
  await waitFor(() => expect(folders()).toHaveLength(3));
  // A WSL project's folders are browsed in WSL's own paths, from where it is: no Windows dialog.
  expect(api.call).toHaveBeenCalledWith("folder.list", { path: "/home/person" });
  expect(api.pick).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Take docs out of the project; the folder stays" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "  Synchord desktop " } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));

  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(api.call).toHaveBeenCalledWith("project.update", { workspaceRoot: "root-a", name: "Synchord desktop", folders: ["/home/person/synchord", "/home/person/tools"] });
  expect(onSaved.mock.calls[0][0]).toMatchObject({ name: "Synchord desktop", folders: ["/home/person/synchord", "/home/person/tools"] });
});

it("does not take a folder twice, and gives a name left empty back to the folder", async () => {
  answers();
  const { folders } = open();
  for (const again of ["docs", "synchord"]) {
    await chooseInBrowser(again);
    expect((await screen.findByRole("alert")).textContent).toBe("That folder is already in the project.");
    expect(folders()).toHaveLength(2);
  }
  // A browser left without a choice changes nothing and says nothing.
  fireEvent.click(screen.getByRole("button", { name: "Add folder…" }));
  fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());

  fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: " " } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(api.call).toHaveBeenCalledWith("project.update", { workspaceRoot: "root-a", name: "synchord", folders: ["/home/person/synchord", "/home/person/docs"] }));
});

// A Windows project keeps a folder inside WSL as Windows reaches it.
it("opens a Windows project's folders in Windows' dialog and keeps one inside WSL there", async () => {
  answers();
  api.pick.mockResolvedValueOnce("\\\\wsl.localhost\\Ubuntu\\home\\person\\tools");
  const { folders } = open({ project: { ...project, workspacePath: "C:\\work\\site", folders: ["C:\\work\\site"], environment: { kind: "windows", serviceId: "win-1" } } });
  fireEvent.click(screen.getByRole("button", { name: "Add folder…" }));
  await waitFor(() => expect(folders()).toHaveLength(2));
  expect(api.pick).toHaveBeenCalledWith("Ubuntu", "windows", true);
  expect(folders()[1]).toContain("\\\\wsl.localhost\\Ubuntu\\home\\person\\tools");
});

it("keeps the dialog and says, in the person's language, why the service refused", async () => {
  api.call.mockRejectedValue(new Error("remote RPC error -32602: Project folders must be available absolute Agent directories"));
  const onSaved = vi.fn();
  render(<LocaleProvider locale="zh-Hans"><ProjectDialog onClose={vi.fn()} onSaved={onSaved} project={project} /></LocaleProvider>);
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  expect((await screen.findByRole("alert")).textContent).toBe("项目的文件夹必须是 Agent 那边现在能访问的文件夹。");
  expect(onSaved).not.toHaveBeenCalled();
  expect(screen.getByRole("dialog")).toBeTruthy();
  // Nothing was lost: it can be corrected and saved again.
  expect((screen.getByRole("button", { name: "保存" }) as HTMLButtonElement).disabled).toBe(false);
});

// A project's setup command runs in each new worktree only once it is turned on, and turning it
// on shows the command whole first, since it runs as the person.
it("turns the project's worktree setup on only after showing the command, and saves it", async () => {
  api.call.mockImplementation(async (method: string, params: Record<string, unknown>) => method === "git.worktree.list"
    ? { repositoryPath: project.workspacePath, repositoryRevision: "r1", repositoryDirty: false, stagedPaths: [], unstagedPaths: [], untrackedPaths: [],
      worktreeincludeRules: [".env.local"], worktreeincludePaths: [".env.local"], worktrees: [] }
    : { project: { ...project, worktreeSetup: params.worktreeSetup } });
  const { onSaved } = open({ project: { ...project, worktreeSetup: { enabled: false, command: "npm ci", timeoutSeconds: 300 } } });
  await screen.findByText(/\.worktreeinclude names 1 rule/);
  const enabled = screen.getByRole("checkbox", { name: "Run it in each new worktree" }) as HTMLInputElement;
  fireEvent.click(enabled);
  const ask = screen.getByRole("alertdialog", { name: "Run this command in new worktrees?" });
  expect(within(ask).getByText("npm ci")).toBeTruthy();
  fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  expect(enabled.checked).toBe(false);
  fireEvent.click(enabled);
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Turn on" }));
  expect(enabled.checked).toBe(true);
  // A changed command is off again until it is asked about.
  fireEvent.change(screen.getByRole("textbox", { name: "Setup command" }), { target: { value: "npm ci && npm run build" } });
  expect(enabled.checked).toBe(false);
  fireEvent.click(enabled);
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Turn on" }));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(api.call).toHaveBeenCalledWith("project.update", expect.objectContaining({ worktreeSetup: { enabled: true, command: "npm ci && npm run build", timeoutSeconds: 300 } }));
});
