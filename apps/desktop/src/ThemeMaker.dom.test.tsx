// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Locale } from "./i18n";
import { LocaleProvider } from "./locale";
import { skinFromColor } from "./skinFromColor";
import { validSkinPackage, type SkinPackage } from "./skinPackages";
import { ThemeMaker } from "./ThemeMaker";

afterEach(cleanup);

function show({ locale = "en", answer }: { locale?: Locale; answer?: string } = {}) {
  const onSave = vi.fn<(skin: SkinPackage) => string | undefined>(() => answer);
  const onClose = vi.fn();
  render(<LocaleProvider locale={locale}><ThemeMaker onClose={onClose} onSave={onSave} /></LocaleProvider>);
  return { onSave, onClose };
}

const value = () => screen.getByRole("textbox", { name: "Color value, such as #3b82f6" }) as HTMLInputElement;
const preview = (index: number) => document.querySelectorAll<HTMLElement>(".theme-maker-previews .theme-preview")[index];

describe("making a theme from one colour", () => {
  it("hands back the theme the colour, the tint and the name make", () => {
    const { onSave } = show();
    fireEvent.change(value(), { target: { value: "#3B82F6" } });
    fireEvent.click(screen.getByRole("radio", { name: "Plainly tinted" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "Harbor" } });
    fireEvent.click(screen.getByRole("button", { name: "Save and use" }));
    expect(onSave).toHaveBeenCalledTimes(1);
    const made = onSave.mock.calls[0][0];
    expect(made).toEqual(skinFromColor("#3b82f6", "tinted", "Harbor"));
    expect(validSkinPackage(made)).toBe(true);
  });

  it("draws both versions as the colour moves", () => {
    show();
    fireEvent.change(value(), { target: { value: "#ffd400" } });
    const made = skinFromColor("#ffd400", "quiet", "")!;
    // The light one is deepened and the dark one keeps the yellow: both show.
    expect(preview(0).style.getPropertyValue("--tp-accent")).toBe(made.palettes.light.accent);
    expect(preview(1).style.getPropertyValue("--tp-accent")).toBe("#ffd400");
    expect(made.palettes.light.accent).not.toBe("#ffd400");
    fireEvent.click(screen.getByRole("radio", { name: "Neutral gray" }));
    expect(preview(0).style.getPropertyValue("--tp-side")).toBe(skinFromColor("#ffd400", "neutral", "")!.palettes.light.sidebar);
  });

  it("starts from a suggestion at a press, and the colour picker and the field agree", () => {
    show();
    fireEvent.click(screen.getByRole("button", { name: "#1e3a8a" }));
    expect(value().value).toBe("#1e3a8a");
    expect((screen.getByLabelText("Pick a color") as HTMLInputElement).value).toBe("#1e3a8a");
    expect(screen.getByRole("button", { name: "#1e3a8a" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.change(screen.getByLabelText("Pick a color"), { target: { value: "#0e7490" } });
    expect(value().value).toBe("#0e7490");
  });

  it("keeps the last colour while a half-typed one is in the field, and refuses to save what is not one", () => {
    const { onSave } = show();
    fireEvent.change(value(), { target: { value: "#3b82f6" } });
    fireEvent.change(value(), { target: { value: "#3b8" } });
    // Three digits are a colour of their own.
    expect(preview(0).style.getPropertyValue("--tp-accent")).toBe(skinFromColor("#33bb88", "quiet", "")!.palettes.light.accent);
    fireEvent.change(value(), { target: { value: "#3b82" } });
    expect(preview(0).style.getPropertyValue("--tp-accent")).toBe(skinFromColor("#33bb88", "quiet", "")!.palettes.light.accent);
    fireEvent.click(screen.getByRole("button", { name: "Save and use" }));
    expect(onSave).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toBe("That is not a color. Write it like #3b82f6.");
    fireEvent.change(value(), { target: { value: "#3b82f6" } });
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("says what the shelf answered when the theme could not be kept, and stays open", () => {
    const { onSave, onClose } = show({ answer: "Synchord keeps up to 8 themes of your own. Remove one, then save this one." });
    fireEvent.keyDown(value(), { key: "Enter" });
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("alert").textContent).toContain("up to 8 themes");
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("speaks the reader's language", () => {
    show({ locale: "zh-Hans" });
    expect(screen.getByRole("region", { name: "用一个颜色生成配色" })).toBeTruthy();
    expect(screen.getAllByRole("radio").map((radio) => radio.closest("label")!.textContent)).toEqual(["中性灰", "略带颜色", "明显带色"]);
    expect(screen.getByRole("button", { name: "保存并使用" })).toBeTruthy();
  });
});
