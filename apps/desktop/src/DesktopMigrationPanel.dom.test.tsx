// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { DesktopMigrationPanel } from "./DesktopMigrationPanel";
import { DEFAULT_DESKTOP_SETTINGS } from "./desktopSettings";
import { MIGRATION_IN_PROGRESS } from "./desktopMigration";

vi.mock("./desktopHost", () => ({ desktopHostKind: () => "electron" }));
afterEach(() => { cleanup(); localStorage.clear(); });

it("requires disconnection for import but not for export", () => {
  render(<DesktopMigrationPanel locale="zh-Hans" connected />);
  expect((screen.getByRole("button", { name: "选择数据文件" }) as HTMLButtonElement).disabled).toBe(true);
  expect((screen.getByRole("button", { name: "导出桌面数据" }) as HTMLButtonElement).disabled).toBe(false);
});

it("explains a rejected file in the selected language without writing data", async () => {
  const view = render(<DesktopMigrationPanel locale="zh-Hans" connected={false} />);
  const before = localStorage.length;
  fireEvent.change(view.container.querySelector('input[type="file"]')!, { target: { files: [{ size: 2, text: async () => "{}" }] } });
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("认不出这个文件"));
  expect(localStorage.length).toBe(before);
  expect(screen.queryByRole("button", { name: "导入并重新加载" })).toBeNull();
});

it("shows source, skipped entries and backup removals before offering apply", async () => {
  const view = render(<DesktopMigrationPanel locale="zh-Hans" connected={false} />);
  const raw = JSON.stringify({ format: "synchord.desktop.migration", version: 1, source: "Known source", createdAt: "2026-09-17", customPet: null,
    entries: [{ key: "synchord.desktop.settings.v11", value: JSON.stringify(DEFAULT_DESKTOP_SETTINGS) }, { key: "unrecognized", value: "{}" }], removeKeys: ["synchord.skin.packages.v1"] });
  fireEvent.change(view.container.querySelector('input[type="file"]')!, { target: { files: [{ size: raw.length, text: async () => raw }] } });
  await waitFor(() => expect(screen.getByRole("button", { name: "导入并重新加载" })).toBeTruthy());
  expect(screen.getByText("来源: Known source")).toBeTruthy();
  expect(screen.getByText("会恢复到备份时的样子，之后新加的桌面数据会被删掉")).toBeTruthy();
  expect(screen.getByText("unrecognized")).toBeTruthy();
  // `null` said the file had no custom companion: nothing is said of one.
  expect(screen.queryByText(/自定义桌宠/)).toBeNull();
});

/** Custom companions were removed: an older file's is left out, in a line, in each language. */
it.each([
  ["en", "Import and reload", "The custom companion in this file is not imported: custom companions have been removed."],
  ["zh-Hans", "导入并重新加载", "此文件中的自定义桌宠不会导入：自定义桌宠功能已移除。"],
  ["ja", "インポートして再読み込み", "このファイルのカスタムマスコットは読み込みません。カスタムマスコット機能は廃止されました。"],
] as const)("imports an older file's records without its custom companion, and says so (%s)", async (locale, apply, said) => {
  const view = render(<DesktopMigrationPanel locale={locale} connected={false} />);
  const raw = JSON.stringify({ format: "synchord.desktop.migration", version: 1, source: "Older profile", createdAt: "2026-11-01",
    customPet: { mimeType: "image/png", dataUrl: "data:image/png;base64,iVBORw0KGgo=", width: 768, height: 1872 },
    entries: [{ key: "synchord.desktop.settings.v11", value: JSON.stringify(DEFAULT_DESKTOP_SETTINGS) }] });
  fireEvent.change(view.container.querySelector('input[type="file"]')!, { target: { files: [{ size: raw.length, text: async () => raw }] } });
  await waitFor(() => expect(screen.getByRole("button", { name: apply })).toBeTruthy());
  expect(screen.getByText(said)).toBeTruthy();
  expect(view.container.querySelector("details")).toBeNull();
});

it("names the retired records an older file carries, which it leaves out", async () => {
  const view = render(<DesktopMigrationPanel locale="en" connected={false} />);
  const raw = JSON.stringify({ format: "synchord.desktop.migration", version: 1, source: "Older profile", createdAt: "2026-09-17",
    entries: [{ key: "synchord.desktop.settings.v11", value: JSON.stringify(DEFAULT_DESKTOP_SETTINGS) },
      { key: "synchord.last-connected-host.v1", value: JSON.stringify({ distro: "Ubuntu", agentdPath: "agentd" }) }] });
  fireEvent.change(view.container.querySelector('input[type="file"]')!, { target: { files: [{ size: raw.length, text: async () => raw }] } });
  await waitFor(() => expect(screen.getByRole("button", { name: "Import and reload" })).toBeTruthy());
  expect(screen.getByText("Ready to import: 1 desktop records")).toBeTruthy();
  expect(screen.getByText("Retired records, left out: synchord.last-connected-host.v1")).toBeTruthy();
  expect(screen.queryByText(/Skipped entries/)).toBeNull();
});

/**
 * The state a force-quit during an import leaves behind. Nothing threw, so
 * nothing rolled back, and without this notice the profile silently holds a
 * mixture of two versions.
 */
it("offers recovery when the previous import never finished", () => {
  localStorage.setItem(MIGRATION_IN_PROGRESS, JSON.stringify({ startedAt: "2026-09-17T09:00:00Z", source: "Installed Tauri" }));
  render(<DesktopMigrationPanel locale="zh-Hans" connected={false} />);
  expect(screen.getByRole("alert").textContent).toContain("上次导入中途断了");
  expect(screen.getByText("开始时间: 2026-09-17T09:00:00Z")).toBeTruthy();
  expect((screen.getByRole("button", { name: "恢复并重新加载" }) as HTMLButtonElement).disabled).toBe(false);
});

it("will not recover while a session is connected, and says nothing when the import finished", () => {
  localStorage.setItem(MIGRATION_IN_PROGRESS, JSON.stringify({ startedAt: "2026-09-17T09:00:00Z", source: "Installed Tauri" }));
  render(<DesktopMigrationPanel locale="zh-Hans" connected />);
  expect((screen.getByRole("button", { name: "恢复并重新加载" }) as HTMLButtonElement).disabled).toBe(true);
  cleanup();
  localStorage.removeItem(MIGRATION_IN_PROGRESS);
  render(<DesktopMigrationPanel locale="zh-Hans" connected={false} />);
  expect(screen.queryByRole("button", { name: "恢复并重新加载" })).toBeNull();
});
