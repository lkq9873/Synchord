// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { InterfaceFontField } from "./InterfaceFontField";
import { LocaleProvider } from "./locale";

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe("the interface font in Settings", () => {
  it("lists the choices and asks for a name only for a font of the person's own", () => {
    const onChange = vi.fn();
    render(<InterfaceFontField custom="" family="system" onChange={onChange} />);
    const select = screen.getByRole("combobox", { name: "Interface font" }) as HTMLSelectElement;
    // An English interface offers Latin faces; Chinese and Japanese their own (below).
    expect([...select.options].map((option) => option.textContent)).toEqual(["System", "Segoe UI", "Serif", "Another font on this computer…"]);
    expect(screen.queryByRole("combobox", { name: "Font name" })).toBeNull();
    fireEvent.change(select, { target: { value: "serif" } });
    expect(onChange).toHaveBeenLastCalledWith({ uiFontFamily: "serif" });
    fireEvent.change(select, { target: { value: "custom" } });
    expect(onChange).toHaveBeenLastCalledWith({ uiFontFamily: "custom" });
  });

  it("offers each language its own faces, and shows a choice another language made as the system font", () => {
    const onChange = vi.fn();
    const { rerender } = render(<LocaleProvider locale="zh-Hans"><InterfaceFontField custom="" family="dengxian" onChange={onChange} /></LocaleProvider>);
    const select = () => screen.getByRole("combobox", { name: "界面字体" }) as HTMLSelectElement;
    expect([...select().options].map((option) => option.textContent)).toEqual(["系统", "思源黑体", "等线", "MiSans", "衬线", "楷体", "本机的其他字体…"]);
    expect(select().value).toBe("dengxian");
    rerender(<LocaleProvider locale="ja"><InterfaceFontField custom="" family="dengxian" onChange={onChange} /></LocaleProvider>);
    const japanese = screen.getByRole("combobox", { name: "UI フォント" }) as HTMLSelectElement;
    expect([...japanese.options].map((option) => option.value)).toEqual(["system", "noto_sans", "yu_gothic", "meiryo", "biz_ud", "serif", "custom"]);
    // A Chinese face is not offered for Japanese: the system's Japanese face shows meanwhile.
    expect(japanese.value).toBe("system");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("takes a font's name as typed, offers the computer's families and saves the name clean", async () => {
    const query = vi.fn(async () => [{ family: "LXGW WenKai" }, { family: "Arial" }, { family: "Arial" }]);
    vi.stubGlobal("queryLocalFonts", query);
    const onChange = vi.fn();
    const { container, rerender } = render(<InterfaceFontField custom="Segoe UI" family="custom" onChange={onChange} />);
    const name = screen.getByRole("combobox", { name: "Font name" }) as HTMLInputElement;
    expect(name.value).toBe("Segoe UI");
    // Listed once the person turns to the field, and once only.
    expect(container.querySelectorAll("datalist option")).toHaveLength(0);
    fireEvent.focus(name);
    await waitFor(() => expect([...container.querySelectorAll("datalist option")].map((option) => option.getAttribute("value"))).toEqual(["Arial", "LXGW WenKai"]));
    fireEvent.focus(name);
    expect(query).toHaveBeenCalledTimes(1);
    // A space before the next word stays in the field while the saved name has none.
    fireEvent.change(name, { target: { value: 'LXGW ' } });
    expect(onChange).toHaveBeenLastCalledWith({ uiFontCustom: "LXGW" });
    rerender(<InterfaceFontField custom="LXGW" family="custom" onChange={onChange} />);
    expect(name.value).toBe("LXGW ");
    fireEvent.change(name, { target: { value: 'LXGW "WenKai"' } });
    expect(onChange).toHaveBeenLastCalledWith({ uiFontCustom: "LXGW WenKai" });
    // Another name saved from elsewhere replaces what was typed.
    rerender(<InterfaceFontField custom="Arial" family="custom" onChange={onChange} />);
    expect(name.value).toBe("Arial");
  });
});
