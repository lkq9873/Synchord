// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DurableProject } from "./generated/DurableProject";
import { WorkspaceSelector, workspaceOptions } from "./WorkspaceSelector";

const picker = vi.hoisted(() => ({ pick: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), pickWorkspacePath: picker.pick }));

const projects: DurableProject[] = [
  { workspaceRoot: "a", workspacePath: "/home/person/Synchord", lastOpenedAtUnixMs: 3 },
  { workspaceRoot: "b", workspacePath: "/home/person/notes", lastOpenedAtUnixMs: 2 },
  { workspaceRoot: "c", workspacePath: "/mnt/c/source/Synchord", lastOpenedAtUnixMs: 1 },
];

const recent = ["/home/person/Synchord", "/home/person/notes", "/mnt/c/source/Synchord"];

function open(props: Partial<Parameters<typeof WorkspaceSelector>[0]> = {}) {
  const onSelect = vi.fn();
  const onManageWorktrees = vi.fn();
  render(
    <WorkspaceSelector
      disabled={false}
      onManageWorktrees={onManageWorktrees}
      onSelect={onSelect}
      projects={projects}
      selectedPath="/home/person/Synchord"
      {...props}
    />,
  );
  fireEvent.click(screen.getByRole("button", { expanded: false }));
  return { onManageWorktrees, onSelect };
}

afterEach(() => { cleanup(); localStorage.clear(); });

describe("a path cut from its start", () => {
  /**
   * A path's span runs right to left, so a long one loses its start rather
   * than its end. Read as right-to-left words, its leading slash was drawn at
   * its end ("home/person/notes/", seen in a build); the path
   * sits in a <bdi> that keeps its own order. jsdom draws no text, so the
   * isolation is what is asserted.
   */
  it("keeps each path's own order, in the list and in the trigger", () => {
    open();
    const listed = [...document.querySelectorAll(".workspace-selector-option-path[title]")];
    expect(listed.map((span) => span.querySelector("bdi")?.textContent)).toEqual(recent);
    expect(document.querySelector(".workspace-selector-path bdi")?.textContent).toBe("/home/person/Synchord");
  });
});

describe("workspace options", () => {
  /**
   * Filtering the recent list and typing a path used to be two controls at
   * opposite ends of the dropdown. Merging them puts one rule in charge of what
   * Enter does, so that rule is asserted away from the DOM.
   */
  it("offers every recent workspace when nothing is typed", () => {
    expect(workspaceOptions(recent, "").map((option) => option.path)).toEqual(recent);
  });

  it("filters on any part of the path, not just the folder name", () => {
    // Two checkouts named Synchord is the case that made the path matter.
    expect(workspaceOptions(recent, "mnt").map((option) => option.path)).toEqual(["/mnt/c/source/Synchord"]);
    expect(workspaceOptions(recent, "synchord").map((option) => option.path)).toEqual([
      "/home/person/Synchord",
      "/mnt/c/source/Synchord",
    ]);
  });

  it("puts a valid typed path first, so Enter takes what was typed", () => {
    const [first] = workspaceOptions(recent, "/home/person/fresh");
    expect(first).toEqual({ path: "/home/person/fresh", typed: true });
  });

  it("never offers a typed path twice when it is already known", () => {
    // Two identical options would look like a choice while doing one thing.
    const options = workspaceOptions(recent, "/home/person/notes");
    expect(options.filter((option) => option.path === "/home/person/notes")).toHaveLength(1);
    expect(options.every((option) => !option.typed)).toBe(true);
  });

  it("does not offer a relative path as usable", () => {
    expect(workspaceOptions(recent, "notes").every((option) => !option.typed)).toBe(true);
  });
});

describe("WorkspaceSelector", () => {
  it("exposes the list as a listbox a keyboard can drive", () => {
    open();
    expect(screen.getByRole("listbox")).toBeTruthy();
    expect(screen.getAllByRole("option")).toHaveLength(3);
    expect(screen.getByRole("combobox")).toBeTruthy();
  });

  it("moves the active option with the arrow keys and commits with Enter", () => {
    // The shipped picker had no keyboard path into the recent list at all.
    const { onSelect } = open();
    const input = screen.getByRole("combobox");
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onSelect).toHaveBeenCalledWith("/home/person/notes");
  });

  it("wraps around rather than stopping at the ends", () => {
    const { onSelect } = open();
    const input = screen.getByRole("combobox");
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onSelect).toHaveBeenCalledWith("/mnt/c/source/Synchord");
  });

  it("keeps the broad-root confirmation, and asks beside the option that needs it", () => {
    // Same safety rule as the shipped picker: a filesystem or drive root is
    // never handed to an Agent on one click.
    const { onSelect } = open();
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "/mnt/c" } });
    fireEvent.click(screen.getAllByRole("option")[0]);
    expect(onSelect).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Use workspace/i }));
    expect(onSelect).toHaveBeenCalledWith("/mnt/c");
  });

  it("does not carry one broad-root confirmation over to another path", () => {
    // A sticky acknowledgement would let confirming "/" pre-confirm "/mnt/c".
    const { onSelect } = open();
    const input = screen.getByRole("combobox");
    fireEvent.change(input, { target: { value: "/mnt/c" } });
    fireEvent.click(screen.getAllByRole("option")[0]);
    fireEvent.change(input, { target: { value: "/home" } });
    fireEvent.click(screen.getAllByRole("option")[0]);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("hands worktrees to their own surface instead of hosting them", () => {
    // The whole reason this component exists: the manager no longer renders
    // inside a 236px dropdown.
    const { onManageWorktrees } = open();
    // "Isolated worktrees" is WorktreeManager's own heading, so this is
    // absent only if the manager really is not rendered here.
    expect(screen.queryByText("Isolated worktrees")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /Worktrees/i }));
    expect(onManageWorktrees).toHaveBeenCalled();
  });
});

// The recent list kept every folder ever used, with no
// way to take one out. Only the list forgets; a folder opened again since
// comes back.
describe("taking a folder out of the recent list", () => {
  it("drops it from the list only, and remembers that", () => {
    const { onSelect } = open();
    fireEvent.click(screen.getByRole("button", { name: "Remove notes from this list" }));
    expect(onSelect).not.toHaveBeenCalled();
    expect(screen.queryByText("/home/person/notes")).toBeNull();
    expect(screen.getByText("/mnt/c/source/Synchord")).toBeTruthy();
    cleanup();
    open();
    expect(screen.queryByText("/home/person/notes")).toBeNull();
  });

  it("brings it back once it is opened again", () => {
    open();
    fireEvent.click(screen.getByRole("button", { name: "Remove notes from this list" }));
    cleanup();
    const later = Date.now() + 1000;
    open({ projects: projects.map((project) => project.workspacePath === "/home/person/notes" ? { ...project, lastOpenedAtUnixMs: later } : project) });
    expect(screen.getByText("/home/person/notes")).toBeTruthy();
  });
});

// A project has a name of its own and several folders.
describe("a named project with several folders", () => {
  const named: DurableProject[] = [
    { workspaceRoot: "a", workspacePath: "/home/person/Synchord", lastOpenedAtUnixMs: 3, name: "Desktop app", folders: ["/home/person/Synchord", "/home/person/docs", "/srv/tools"] },
    { workspaceRoot: "b", workspacePath: "/home/person/notes", lastOpenedAtUnixMs: 2 },
  ];

  it("is found by its name as well as by its path", () => {
    const names = new Map([["/home/person/Synchord", "Desktop app"]]);
    expect(workspaceOptions(recent, "desktop", names).map((option) => option.path)).toEqual(["/home/person/Synchord"]);
    expect(workspaceOptions(recent, "synchord", names).map((option) => option.path)).toEqual(["/home/person/Synchord", "/mnt/c/source/Synchord"]);
  });

  it("is shown by its name, with the folders a conversation takes along", () => {
    open({ projects: named });
    const trigger = screen.getByRole("button", { expanded: true });
    expect(trigger.textContent).toContain("Desktop app");
    expect(trigger.textContent).toContain("Also: docs, tools");
    expect(screen.getByRole("option", { name: /Desktop app/ })).toBeTruthy();
    // A folder that was given no name keeps its own.
    expect(screen.getByRole("option", { name: /notes/ })).toBeTruthy();
  });

  it("says nothing of other folders for a project that has only its own", () => {
    open({ projects: named, selectedPath: "/home/person/notes" });
    expect(screen.getByRole("button", { expanded: true }).textContent).not.toContain("Also");
  });
});

describe("starting with no project (G13)", () => {
  it("is offered first while nothing is typed, and said on the trigger once chosen", () => {
    const onChoose = vi.fn();
    open({ withoutProject: { chosen: false, onChoose } });
    const options = screen.getAllByRole("option");
    expect(options[0]?.textContent).toContain("No project");
    expect(options[0]?.textContent).toContain("Runs in a folder Synchord makes for it");
    fireEvent.click(options[0]!);
    expect(onChoose).toHaveBeenCalledOnce();
    cleanup();
    render(<WorkspaceSelector disabled={false} onSelect={vi.fn()} projects={projects} selectedPath="/home/person/Synchord" withoutProject={{ chosen: true, onChoose }} />);
    const trigger = screen.getByRole("button", { expanded: false });
    expect(trigger.textContent).toContain("No project");
    expect(trigger.textContent).not.toContain("/home/person/Synchord");
  });

  it("gives way to a typed path", () => {
    open({ withoutProject: { chosen: false, onChoose: vi.fn() } });
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "notes" } });
    expect(screen.getAllByRole("option").map((option) => option.textContent)).not.toContain(expect.stringContaining("No project"));
    expect(screen.queryByText("No project")).toBeNull();
  });
});

describe("both services running", () => {
  const sides: DurableProject[] = [
    { workspaceRoot: "w1", workspacePath: "/home/person/Synchord", lastOpenedAtUnixMs: 4, environment: { serviceId: "wsl-1", kind: "wsl", distribution: "Ubuntu" } },
    { workspaceRoot: "n1", workspacePath: "C:\\work\\site", lastOpenedAtUnixMs: 3, environment: { serviceId: "win-1", kind: "windows" } },
    { workspaceRoot: "w2", workspacePath: "/home/person/notes", lastOpenedAtUnixMs: 2, environment: { serviceId: "wsl-1", kind: "wsl", distribution: "Ubuntu" } },
  ];
  const places = new Map([["/home/person/Synchord", "WSL"], ["C:\\work\\site", "Windows"], ["/home/person/notes", "WSL"]]);

  it("lists each side's projects together under its name", () => {
    open({ projects: sides, sides: { places } });
    const list = screen.getByRole("listbox");
    const items = [...list.querySelectorAll("li")].map((item) => item.classList.contains("workspace-selector-group") ? `# ${item.textContent}` : item.querySelector(".workspace-selector-option-path")?.textContent);
    expect(items).toEqual(["# WSL", "/home/person/Synchord", "/home/person/notes", "# Windows", "C:\\work\\site"]);
  });

  // The start page's list holds one side's projects and makes a new one with
  // the New project card, which asks where its folders are.
  it("offers a new project at its foot in place of opening a folder", () => {
    const onNewProject = vi.fn();
    open({ projects: sides.filter((project) => project.environment?.kind === "windows"), onNewProject });
    expect(screen.queryByRole("button", { name: "Open folder…" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "New project" }));
    expect(onNewProject).toHaveBeenCalledOnce();
    expect(picker.pick).not.toHaveBeenCalled();
    // Chosen, the list closes for the card.
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("says a side has no projects yet, below choosing none", () => {
    open({ projects: [], withoutProject: { chosen: false, onChoose: vi.fn() }, emptyNote: "No projects on This computer yet", onNewProject: vi.fn() });
    const list = screen.getByRole("listbox");
    expect([...list.querySelectorAll("li")].map((item) => item.textContent)).toEqual([
      expect.stringContaining("No project"),
      "No projects on This computer yet",
    ]);
  });
});

// A drive opened on Windows could not be chosen.
describe("a broad root opened with Browse", () => {
  it("is confirmed where the list shows nothing of it, then chosen", async () => {
    picker.pick.mockResolvedValue("C:\\");
    const { onSelect } = open();
    fireEvent.click(screen.getByRole("button", { name: "Open folder…" }));
    const confirm = await screen.findByText("C:\\");
    expect(confirm.closest(".workspace-selector-confirm")).toBeTruthy();
    expect(onSelect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Use workspace" }));
    expect(onSelect).toHaveBeenCalledWith("C:\\");
  });
});

describe("the path hint", () => {
  const hint = () => screen.queryByText(/Type the whole path/);
  const type = (value: string) => fireEvent.change(screen.getByRole("combobox"), { target: { value } });

  it("is said of a path being typed, never of a name filtering the list", () => {
    open();
    type("notes");
    expect(hint()).toBeNull();
    type("C:");
    expect(hint()).toBeTruthy();
    type("C:\\");
    expect(hint()).toBeNull();
    type("home/person");
    expect(hint()).toBeTruthy();
    type("/home/person");
    expect(hint()).toBeNull();
  });
});
