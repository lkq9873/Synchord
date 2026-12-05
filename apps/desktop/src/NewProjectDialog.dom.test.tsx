// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import type { ListFoldersResponse } from "./generated/ListFoldersResponse";
import { NewProjectDialog } from "./NewProjectDialog";
import { wslPathOf, type ProjectSide } from "./ProjectSides";

afterEach(cleanup);

const both: ProjectSide[] = [
  { environment: "windows", name: "This computer", detail: "Windows" },
  { environment: "wsl", name: "WSL · Ubuntu" },
];

/** WSL's folders as the service lists them: home, then a level down, then one with none. */
const listings: Record<string, ListFoldersResponse> = {
  home: { path: "/home/person", parent: "/home", truncated: false, folders: [
    { name: ".cache", path: "/home/person/.cache", hidden: true },
    { name: "projects", path: "/home/person/projects", hidden: false },
    { name: "synchord-work", path: "/home/person/synchord-work", hidden: false },
  ] },
  "/home/person/projects": { path: "/home/person/projects", parent: "/home/person", truncated: false, folders: [{ name: "Synchord", path: "/home/person/projects/Synchord", hidden: false }] },
  "/home/person/projects/Synchord": { path: "/home/person/projects/Synchord", parent: "/home/person/projects", truncated: false, folders: [] },
};

function card(props: Partial<Parameters<typeof NewProjectDialog>[0]> = {}) {
  const listFolders = vi.fn(async (_environment: string, path?: string) => listings[path ?? "home"]);
  const pickWindowsFolder = vi.fn(async (): Promise<string | null> => null);
  const onCreate = vi.fn(async () => undefined);
  const onClose = vi.fn();
  render(<NewProjectDialog initialSide="wsl" listFolders={listFolders} onClose={onClose} onCreate={onCreate} pickWindowsFolder={pickWindowsFolder} sides={both} wslDistro="Ubuntu" {...props} />);
  return { listFolders, pickWindowsFolder, onCreate, onClose, dialog: screen.getByRole("dialog") };
}

const folderNames = (dialog: HTMLElement) => [...dialog.querySelectorAll(".folder-browser-list button")].map((button) => button.textContent);

it("browses WSL's folders in the card from its home, and creates the project in the one it is in", async () => {
  const { listFolders, onCreate, dialog } = card();
  expect(within(dialog).getByRole("button", { name: "Create project" })).toHaveProperty("disabled", true);
  fireEvent.click(within(dialog).getByRole("button", { name: "Add a folder on WSL · Ubuntu" }));
  fireEvent.click(within(dialog).getByRole("menuitemradio", { name: /WSL · Ubuntu/ }));
  // No Windows dialog: WSL's own folders, from its home, the hidden ones put away.
  await waitFor(() => expect(folderNames(dialog)).toEqual(["projects", "synchord-work"]));
  expect(listFolders).toHaveBeenCalledWith("wsl", undefined);
  expect(within(dialog).getByRole("heading", { name: "Choose a folder on WSL · Ubuntu" })).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Show 1 hidden folder" }));
  expect(folderNames(dialog)).toEqual(["projects", "synchord-work", ".cache"]);
  fireEvent.click(within(dialog).getByRole("button", { name: "projects" }));
  await waitFor(() => expect(folderNames(dialog)).toEqual(["Synchord"]));
  fireEvent.click(within(dialog).getByRole("button", { name: "Synchord" }));
  await waitFor(() => expect(within(dialog).getByText("No folders here.")).toBeTruthy());
  expect(within(dialog).getByRole("textbox", { name: "Folder" })).toHaveProperty("value", "/home/person/projects/Synchord");
  fireEvent.click(within(dialog).getByRole("button", { name: "Use this folder" }));
  // Back on the card, the folder listed and its side said.
  expect(within(dialog).getByRole("list", { name: "Source folders" }).textContent).toContain("/home/person/projects/Synchord");
  expect(dialog.querySelector(".new-project-side")?.textContent).toBe("WSL · Ubuntu");
  fireEvent.change(within(dialog).getByRole("textbox", { name: /Project name/ }), { target: { value: "Site" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Create project" }));
  await waitFor(() => expect(onCreate).toHaveBeenCalledWith({ environment: "wsl", name: "Site", folders: ["/home/person/projects/Synchord"] }));
});

it("goes up a folder, and to a folder typed", async () => {
  const { listFolders, dialog } = card();
  fireEvent.click(within(dialog).getByRole("button", { name: "Add a folder on WSL · Ubuntu" }));
  fireEvent.click(within(dialog).getByRole("menuitemradio", { name: /WSL · Ubuntu/ }));
  await waitFor(() => expect(folderNames(dialog)).toEqual(["projects", "synchord-work"]));
  const path = within(dialog).getByRole("textbox", { name: "Folder" });
  fireEvent.change(path, { target: { value: "/home/person/projects/Synchord" } });
  fireEvent.submit(path.closest("form")!);
  await waitFor(() => expect(listFolders).toHaveBeenLastCalledWith("wsl", "/home/person/projects/Synchord"));
  // Read before going up: a folder being read cannot be left for its parent yet.
  await within(dialog).findByText("No folders here.");
  fireEvent.click(within(dialog).getByRole("button", { name: "Up one folder" }));
  await waitFor(() => expect(listFolders).toHaveBeenLastCalledWith("wsl", "/home/person/projects"));
  await waitFor(() => expect(folderNames(dialog)).toEqual(["Synchord"]));
});

// The person chose B: a WSL folder picked on This computer stays
// a Windows project, said with what it costs, and can be moved to WSL.
it("keeps a WSL folder chosen on This computer on Windows, says what it costs, and moves it to WSL when asked", async () => {
  const pickWindowsFolder = vi.fn(async () => "\\\\wsl.localhost\\Ubuntu\\home\\person\\projects\\Synchord");
  const { onCreate, listFolders, dialog } = card({ initialSide: "windows", pickWindowsFolder });
  fireEvent.click(within(dialog).getByRole("button", { name: "Add a folder on This computer" }));
  fireEvent.click(within(dialog).getByRole("menuitemradio", { name: /This computer/ }));
  const note = await within(dialog).findByRole("note");
  expect(pickWindowsFolder).toHaveBeenCalledOnce();
  expect(listFolders).not.toHaveBeenCalled();
  expect(note.textContent).toContain("This folder is inside WSL");
  expect(note.textContent).toContain("dubious ownership");
  expect(dialog.querySelector(".new-project-side")?.textContent).toBe("This computer");
  fireEvent.click(within(note).getByRole("button", { name: "Add it on WSL · Ubuntu instead" }));
  expect(within(dialog).queryByRole("note")).toBeNull();
  expect(within(dialog).getByRole("list", { name: "Source folders" }).textContent).toContain("/home/person/projects/Synchord");
  expect(dialog.querySelector(".new-project-side")?.textContent).toBe("WSL · Ubuntu");
  fireEvent.click(within(dialog).getByRole("button", { name: "Create project" }));
  await waitFor(() => expect(onCreate).toHaveBeenCalledWith({ environment: "wsl", folders: ["/home/person/projects/Synchord"] }));
});

it("creates a WSL folder on Windows when it is left there, and offers no move for another distribution's", async () => {
  const pickWindowsFolder = vi.fn(async () => "\\\\wsl.localhost\\Debian\\home\\person\\notes");
  const { onCreate, dialog } = card({ initialSide: "windows", pickWindowsFolder });
  fireEvent.click(within(dialog).getByRole("button", { name: "Add a folder on This computer" }));
  fireEvent.click(within(dialog).getByRole("menuitemradio", { name: /This computer/ }));
  const note = await within(dialog).findByRole("note");
  expect(within(note).queryByRole("button")).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Create project" }));
  await waitFor(() => expect(onCreate).toHaveBeenCalledWith({ environment: "windows", folders: ["\\\\wsl.localhost\\Debian\\home\\person\\notes"] }));
});

it("adds on its only side at once, and keeps a project's folders on one side", async () => {
  const pickWindowsFolder = vi.fn()
    .mockResolvedValueOnce("C:\\work\\site")
    .mockResolvedValueOnce("C:\\work\\site")
    .mockResolvedValueOnce("D:\\assets");
  const { onCreate, dialog } = card({ initialSide: "windows", sides: [both[0]], pickWindowsFolder });
  expect(within(dialog).queryByRole("button", { name: /Add a folder on/ })).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Add folder" }));
  await waitFor(() => expect(within(dialog).getByRole("list", { name: "Source folders" }).textContent).toContain("C:\\work\\site"));
  expect(within(dialog).queryByRole("note")).toBeNull();
  // The same folder twice is said, not listed twice; a second one joins it.
  fireEvent.click(within(dialog).getByRole("button", { name: "Add folder" }));
  expect(await within(dialog).findByRole("alert")).toHaveProperty("textContent", "That folder is already in the project.");
  fireEvent.click(within(dialog).getByRole("button", { name: "Add folder" }));
  await waitFor(() => expect(within(dialog).getByRole("list", { name: "Source folders" }).textContent).toContain("D:\\assets"));
  fireEvent.click(within(dialog).getByRole("button", { name: "Create project" }));
  await waitFor(() => expect(onCreate).toHaveBeenCalledWith({ environment: "windows", folders: ["C:\\work\\site", "D:\\assets"] }));
});

it("leaves the folder browser on Escape before the card", async () => {
  const { onClose, dialog } = card();
  fireEvent.click(within(dialog).getByRole("button", { name: "Add a folder on WSL · Ubuntu" }));
  fireEvent.click(within(dialog).getByRole("menuitemradio", { name: /WSL · Ubuntu/ }));
  await waitFor(() => expect(folderNames(dialog)).toEqual(["projects", "synchord-work"]));
  fireEvent.keyDown(document, { key: "Escape" });
  expect(within(dialog).getByRole("heading", { name: "New project" })).toBeTruthy();
  expect(onClose).not.toHaveBeenCalled();
  fireEvent.keyDown(document, { key: "Escape" });
  expect(onClose).toHaveBeenCalledOnce();
});

it("names a Windows path into WSL as WSL does, only in WSL's own distribution", () => {
  expect(wslPathOf("\\\\wsl.localhost\\Ubuntu\\home\\person\\projects\\Synchord", "Ubuntu")).toBe("/home/person/projects/Synchord");
  expect(wslPathOf("\\\\wsl$\\ubuntu\\home\\person\\", "Ubuntu")).toBe("/home/person");
  expect(wslPathOf("\\\\wsl.localhost\\Ubuntu", "Ubuntu")).toBe("/");
  expect(wslPathOf("\\\\wsl.localhost\\Debian\\home\\person", "Ubuntu")).toBeUndefined();
  expect(wslPathOf("C:\\work\\site", "Ubuntu")).toBeUndefined();
  expect(wslPathOf("\\\\wsl.localhost\\Ubuntu\\home", undefined)).toBeUndefined();
});
