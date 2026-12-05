// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Locale } from "./i18n";
import { LocaleProvider } from "./locale";
import { BUILTIN_SKINS, DEFAULT_SKIN, type SkinPackage } from "./skinPackages";
import { ThemePicker } from "./ThemePicker";

afterEach(cleanup);

function show({ locale = "en", activeId = "cloud", imported = [], onMake, onRemove }: { locale?: Locale; activeId?: string; imported?: SkinPackage[]; onMake?: () => void; onRemove?: (id: string) => void } = {}) {
  const onSelect = vi.fn();
  render(<LocaleProvider locale={locale}><ThemePicker activeId={activeId} mode="dark" onMake={onMake} onRemove={onRemove} onSelect={onSelect} skins={[...BUILTIN_SKINS, ...imported]} /></LocaleProvider>);
  return onSelect;
}

function names(group: string): string[] {
  return within(screen.getByRole("region", { name: group })).getAllByRole("radio").map((radio) => radio.closest("label")!.textContent!);
}

describe("theme picker", () => {
  /**
   * The colours round the wheel, then the Agents' own themes; neutral and
   * colourful are no longer two groups. Every built-in
   * lands in exactly one group.
   */
  it("shows every built-in once: the colours round the wheel, then the Agents' own", () => {
    show();
    expect(names("Colors")).toEqual(["White", "Cloud", "Paper", "Crimson", "Clay", "Amber", "Jade", "Teal", "Sky", "Mist", "Wisteria", "Plum", "Blossom", "High contrast"]);
    expect(names("Agent themes")).toEqual(["Codex", "Claude Code", "Antigravity", "Grok Build", "Muse Code"]);
    expect(screen.getAllByRole("radio")).toHaveLength(BUILTIN_SKINS.length);
    expect(screen.queryByRole("region", { name: "Your own" })).toBeNull();
  });

  /**
   * Seven fit a row of the settings dialog at its usual width, and the user
   * asked for the colours to fill two: a count that leaves a
   * short last row is what this would catch.
   */
  it("has colours for two full rows of seven", () => {
    show();
    expect(names("Colors")).toHaveLength(14);
  });

  it("marks the theme in use and hands back the one chosen", () => {
    const onSelect = show({ activeId: "cloud" });
    expect((screen.getByRole("radio", { name: "Cloud" }) as HTMLInputElement).checked).toBe(true);
    expect((screen.getByRole("radio", { name: "Teal" }) as HTMLInputElement).checked).toBe(false);
    fireEvent.click(screen.getByRole("radio", { name: "Teal" }));
    expect(onSelect).toHaveBeenCalledWith("teal");
  });

  it("draws each theme in its own colors for the mode in use", () => {
    show();
    const preview = document.querySelector<HTMLElement>('[data-skin="mist"] .theme-preview')!;
    const mist = BUILTIN_SKINS.find((skin) => skin.id === "mist")!.palettes.dark;
    expect(preview.style.getPropertyValue("--tp-accent")).toBe(mist.accent);
    // The window's page is the theme's page, and its composer the card the
    // workbench draws: lighter than the page, with none of the accent in it.
    expect(preview.style.getPropertyValue("--tp-bg")).toBe(mist.panel);
    expect(preview.style.getPropertyValue("--tp-panel")).toBe(mist.panelRaised);
    expect(preview.querySelector(".theme-preview-composer")!.childElementCount).toBe(0);
    const light = document.querySelector<HTMLElement>('[data-skin="clay"] .theme-preview')!;
    expect(light).toBeTruthy();
  });

  it("draws a light theme's composer on the field's own ground", () => {
    const onSelect = vi.fn();
    cleanup();
    render(<LocaleProvider locale="en"><ThemePicker activeId="cloud" mode="light" onSelect={onSelect} skins={BUILTIN_SKINS} /></LocaleProvider>);
    const clay = BUILTIN_SKINS.find((skin) => skin.id === "clay")!.palettes.light;
    const preview = document.querySelector<HTMLElement>('[data-skin="clay"] .theme-preview')!;
    expect(preview.style.getPropertyValue("--tp-bg")).toBe(clay.panel);
    expect(preview.style.getPropertyValue("--tp-panel")).toBe(clay.input);
  });

  it("names the shelf's own themes in the reader's language and keeps the given names", () => {
    show({ locale: "zh-Hans" });
    expect(names("颜色")).toEqual(["纯白", "云白", "素纸", "绯红", "陶土", "琥珀", "翡翠", "松石", "晴空", "雾蓝", "紫藤", "梅紫", "樱粉", "高对比度"]);
    expect(names("Agent 主题")).toEqual(["Codex", "Claude Code", "Antigravity", "Grok Build", "Muse Code"]);
  });

  it("puts an imported theme in a group of its own, under its own name", () => {
    const forest = { ...DEFAULT_SKIN, id: "forest", name: "Forest" };
    show({ activeId: "forest", imported: [forest] });
    expect(names("Your own")).toEqual(["Forest"]);
    expect((screen.getByRole("radio", { name: "Forest" }) as HTMLInputElement).checked).toBe(true);
    // Nothing here to take it off the shelf or to make another, unasked.
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("ends a person's own themes in the tile that makes one, even before there is any", () => {
    const onMake = vi.fn();
    show({ onMake });
    const own = screen.getByRole("region", { name: "Your own" });
    expect(within(own).queryAllByRole("radio")).toHaveLength(0);
    fireEvent.click(within(own).getByRole("button", { name: "Custom color" }));
    expect(onMake).toHaveBeenCalledTimes(1);
  });

  it("takes one of a person's own themes off the shelf, and never a built-in", () => {
    const onRemove = vi.fn();
    const forest = { ...DEFAULT_SKIN, id: "forest", name: "Forest" };
    const dusk = { ...DEFAULT_SKIN, id: "dusk", name: "Dusk" };
    show({ imported: [forest, dusk], onRemove });
    expect(screen.getAllByRole("button").map((button) => button.getAttribute("aria-label"))).toEqual(["Remove Forest", "Remove Dusk"]);
    fireEvent.click(screen.getByRole("button", { name: "Remove Dusk" }));
    expect(onRemove).toHaveBeenCalledWith("dusk");
    // Choosing it is still the card's own job.
    fireEvent.click(screen.getByRole("radio", { name: "Dusk" }));
    expect(onRemove).toHaveBeenCalledTimes(1);
  });
});
