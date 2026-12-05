// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorkbenchMenu } from "./WorkbenchMenu";

afterEach(cleanup);
const controls = { onAgentUpdates: vi.fn(), onUsage: vi.fn(), onToolsExtensions: vi.fn(), onSettings: vi.fn(), onHistory: vi.fn(), onToggleTheme: vi.fn(), onEditProfile: vi.fn(), dark: false, settingsShortcut: "Ctrl+,", profile: { name: "" }, name: "" };
beforeEach(() => vi.resetAllMocks());

it("opens settings and restores focus to the mark after the action", () => {
  render(<WorkbenchMenu {...controls} connected />);
  const trigger = screen.getByRole("button", { name: "Synchord menu" });
  fireEvent.click(trigger);
  fireEvent.click(screen.getByRole("menuitem", { name: /Settings/ }));
  expect(controls.onSettings).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

it("opens usage and updates as two pages from the menu, which reads nothing itself", () => {
  render(<WorkbenchMenu {...controls} connected />);
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Usage and accounts" }));
  expect(controls.onUsage).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Agent updates" }));
  expect(controls.onAgentUpdates).toHaveBeenCalledOnce();
  expect(controls.onUsage).toHaveBeenCalledOnce();
});

it("opens Tools & extensions from its own menu entry", () => {
  render(<WorkbenchMenu {...controls} connected />);
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Tools & extensions" }));
  expect(controls.onToolsExtensions).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
});

it("provides history and theme actions through keyboard navigation", () => {
  render(<WorkbenchMenu {...controls} connected />);
  const trigger = screen.getByRole("button", { name: "Synchord menu" });
  fireEvent.keyDown(trigger, { key: "ArrowUp" });
  // The heading is the first entry: the person's own profile.
  const heading = screen.getByRole("menuitem", { name: /Edit profile/ });
  expect(document.activeElement).toBe(heading);
  fireEvent.keyDown(heading, { key: "ArrowDown" });
  const usage = screen.getByRole("menuitem", { name: "Usage and accounts" });
  expect(document.activeElement).toBe(usage);
  fireEvent.keyDown(usage, { key: "ArrowDown" });
  const updates = screen.getByRole("menuitem", { name: "Agent updates" });
  expect(document.activeElement).toBe(updates);
  fireEvent.keyDown(updates, { key: "ArrowDown" });
  const extensions = screen.getByRole("menuitem", { name: "Tools & extensions" });
  expect(document.activeElement).toBe(extensions);
  fireEvent.keyDown(extensions, { key: "ArrowDown" });
  const history = screen.getByRole("menuitem", { name: "History" });
  expect(document.activeElement).toBe(history);
  fireEvent.click(history);
  expect(controls.onHistory).toHaveBeenCalledOnce();
  fireEvent.click(trigger);
  fireEvent.keyDown(screen.getByRole("menu"), { key: "End" });
  const theme = screen.getByRole("menuitem", { name: "Use dark theme" });
  expect(document.activeElement).toBe(theme);
  fireEvent.click(theme);
  expect(controls.onToggleTheme).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
});

it("dismisses on outside focus or pointer", () => {
  render(<><WorkbenchMenu {...controls} connected /><button>Outside</button></>);
  const trigger = screen.getByRole("button", { name: "Synchord menu" });
  fireEvent.click(trigger);
  act(() => screen.getByRole("button", { name: "Outside" }).focus());
  expect(screen.queryByRole("menu")).toBeNull();
  fireEvent.click(trigger);
  fireEvent.pointerDown(screen.getByRole("button", { name: "Outside" }));
  expect(screen.queryByRole("menu")).toBeNull();
});

it("keeps offline settings reachable and skips disabled history when navigating", () => {
  render(<WorkbenchMenu {...controls} connected={false} />);
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  expect((screen.getByRole("menuitem", { name: "History" }) as HTMLButtonElement).disabled).toBe(true);
  // Opened on its first entry, the person's own picture and name.
  fireEvent.keyDown(screen.getByRole("menuitem", { name: /Edit profile/ }), { key: "ArrowDown" });
  fireEvent.keyDown(screen.getByRole("menuitem", { name: "Usage and accounts" }), { key: "ArrowDown" });
  fireEvent.keyDown(screen.getByRole("menuitem", { name: "Agent updates" }), { key: "ArrowDown" });
  fireEvent.keyDown(screen.getByRole("menuitem", { name: "Tools & extensions" }), { key: "ArrowDown" });
  const settings = screen.getByRole("menuitem", { name: /Settings/ });
  expect(document.activeElement).toBe(settings);
  fireEvent.click(settings);
  expect(controls.onSettings).toHaveBeenCalledOnce();
});

/**
 * The menu had both the person's picture and name at its
 * top and an "Edit profile" row among the application's own entries. The
 * heading is that way in now, and says so under the name.
 */
it("shows the user rather than Synchord's mark, and opens their profile from the picture and name", () => {
  render(<WorkbenchMenu {...controls} connected name="Ada Lovelace" profile={{ name: "Ada Lovelace" }} />);
  const trigger = screen.getByRole("button", { name: "Synchord menu" });
  // The corner is the person, picture and name, and no dot while every service answers.
  expect(trigger.textContent).toBe("ALAda Lovelace");
  expect(trigger.querySelector(".workbench-menu-attention")).toBeNull();
  fireEvent.click(trigger);
  const heading = screen.getByRole("menuitem", { name: /Ada Lovelace/ });
  expect(heading.textContent).toContain("Edit profile");
  expect(screen.getAllByRole("menuitem", { name: /Edit profile/ })).toEqual([heading]);
  fireEvent.click(heading);
  expect(controls.onEditProfile).toHaveBeenCalledOnce();
  expect(screen.queryByRole("menu")).toBeNull();
});

it("carries a dot on the picture while a service does not answer", () => {
  render(<WorkbenchMenu {...controls} attention connected name="Ada Lovelace" profile={{ name: "Ada Lovelace" }} />);
  expect(screen.getByRole("button", { name: "Synchord menu" }).querySelector(".workbench-menu-attention")).not.toBeNull();
});

it("keeps the application's own entries below the line and the pages above it", () => {
  render(<WorkbenchMenu {...controls} connected onUsageStats={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: "Synchord menu" }));
  const menu = screen.getByRole("menu");
  const entries = Array.from(menu.children).map((child) => child.getAttribute("role") === "separator" ? "|" : child.textContent);
  expect(entries.slice(1)).toEqual(["Usage and accounts", "Token usage", "Agent updates", "Tools & extensions", "History", "|", "SettingsCtrl+,", "Use dark theme"]);
});

it("shows a figure for nobody named, and a picture once there is one", () => {
  const { container, rerender } = render(<WorkbenchMenu {...controls} connected />);
  expect(container.querySelector(".workbench-menu-trigger svg")).toBeTruthy();
  rerender(<WorkbenchMenu {...controls} connected name="Kai" profile={{ name: "Kai", avatar: { mimeType: "image/png", width: 1, height: 1, dataUrl: "data:image/png;base64,AA==" } }} />);
  expect(container.querySelector<HTMLImageElement>(".workbench-menu-trigger img")?.src).toBe("data:image/png;base64,AA==");
});
