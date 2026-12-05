// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { pluginDirName, usePluginDirPicker } from "./GrokPluginDir";
import { LocaleProvider } from "./locale";
import { PluginDirChoices, WebSearchChoices } from "./StartAgent";

const host = vi.hoisted(() => ({ pick: vi.fn() }));
vi.mock("./rpc", async (original) => ({ ...await original<typeof import("./rpc")>(), pickWorkspacePath: host.pick }));

afterEach(() => { cleanup(); vi.clearAllMocks(); });

// Grok Build's start-only choices, beside it in the Agent menu: its web search, and a plugin directory used only after a
// dialog has said what it trusts.
function Panel({ value, onChange, onWebSearch, webSearch = true }: { value?: string; onChange: (path: string | undefined) => void; onWebSearch: (on: boolean) => void; webSearch?: boolean }) {
  const picker = usePluginDirPicker({ onChange, distro: "Ubuntu" });
  return <>
    <WebSearchChoices on={webSearch} onChoose={onWebSearch} />
    <PluginDirChoices failure={picker.failure} onChoose={picker.pick} onRemove={() => onChange(undefined)} picking={picker.picking} pluginDir={value} pluginDirName={value && pluginDirName(value)} />
    {picker.dialog}
  </>;
}
const press = async (role: "button" | "option", name: string | RegExp) => { await act(async () => { fireEvent.click(screen.getByRole(role, { name })); }); };
const panel = (value?: string, webSearch = true) => {
  const onChange = vi.fn(), onWebSearch = vi.fn();
  render(<LocaleProvider locale="zh-Hans"><Panel onChange={onChange} onWebSearch={onWebSearch} value={value} webSearch={webSearch} /></LocaleProvider>);
  return { onChange, onWebSearch };
};

describe("Grok Build's own choices beside it in the Agent menu", () => {
  it("offers its web search, on unless turned off, as chosen before it starts", async () => {
    const { onWebSearch } = panel();
    expect(screen.getByRole("listbox", { name: "网页搜索" })).toBeTruthy();
    expect(screen.getByRole("option", { name: /^开/ }).getAttribute("aria-selected")).toBe("true");
    await press("option", /^关/);
    expect(onWebSearch).toHaveBeenCalledWith(false);
  });

  it("uses a folder only after a dialog has said what it trusts", async () => {
    host.pick.mockResolvedValue("/home/person/grok-plugins/review-kit");
    const { onChange } = panel();
    expect(screen.getByRole("option", { name: "不用" }).getAttribute("aria-selected")).toBe("true");
    await press("option", /^选择文件夹/);
    expect(host.pick).toHaveBeenCalledWith("Ubuntu");
    const dialog = screen.getByRole("dialog").textContent;
    expect(dialog).toContain("信任 review-kit 这个文件夹？");
    expect(dialog).toContain("/home/person/grok-plugins/review-kit");
    expect(dialog).toContain("hooks（hooks/）：Grok 用工具时，会运行里面写的命令");
    expect(dialog).toContain("MCP 服务器（.mcp.json）：会作为程序启动");
    expect(onChange).not.toHaveBeenCalled();
    await press("button", "信任并使用");
    expect(onChange).toHaveBeenCalledWith("/home/person/grok-plugins/review-kit");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("says what Claude Code loads from a folder chosen beside it", async () => {
    host.pick.mockResolvedValue("/home/person/claude-plugins");
    const onChange = vi.fn();
    function Claude() {
      const picker = usePluginDirPicker({ onChange, agent: "claude" });
      return <><PluginDirChoices failure={picker.failure} onChoose={picker.pick} onRemove={() => onChange(undefined)} picking={picker.picking} />{picker.dialog}</>;
    }
    render(<LocaleProvider locale="zh-Hans"><Claude /></LocaleProvider>);
    expect(screen.getByRole("listbox", { name: "插件目录" })).toBeTruthy();
    await press("option", /^选择文件夹/);
    const dialog = screen.getByRole("dialog").textContent;
    expect(dialog).toContain("Claude Code · 插件目录");
    expect(dialog).toContain("Claude Code 会加载这个文件夹里的插件");
    expect(dialog).toContain("hooks：Claude Code 用工具时，会运行里面写的命令");
    expect(dialog).not.toContain("Grok");
    await press("button", "信任并使用");
    expect(onChange).toHaveBeenCalledWith("/home/person/claude-plugins");
  });

  it("changes nothing when the dialog is cancelled or no usable folder comes back", async () => {
    host.pick.mockResolvedValueOnce("/home/person/grok-plugins/review-kit").mockResolvedValueOnce(null).mockResolvedValueOnce("relative/folder");
    const { onChange } = panel();
    await press("option", /^选择文件夹/);
    await press("button", "取消");
    expect(screen.queryByRole("dialog")).toBeNull();
    await press("option", /^选择文件夹/);
    await press("option", /^选择文件夹/);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("names the chosen folder, takes it away with 不用, and says why a picker failed", async () => {
    const { onChange } = panel("/home/person/grok-plugins/review-kit");
    const chosen = screen.getByRole("option", { name: /^review-kit/ });
    expect(chosen.getAttribute("aria-selected")).toBe("true");
    expect(chosen.title).toBe("review-kit\n/home/person/grok-plugins/review-kit");
    await press("option", "不用");
    expect(onChange).toHaveBeenCalledWith(undefined);
    cleanup();
    host.pick.mockRejectedValue(new Error("找不到 WSL 发行版 Ubuntu"));
    panel();
    await press("option", /^选择文件夹/);
    expect(screen.getByRole("alert").textContent).toBe("找不到 WSL 发行版 Ubuntu");
  });
});
