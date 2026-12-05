// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { FileMentionMenu, mentionEntries } from "./FileMentionMenu";
import { LocaleProvider } from "./locale";

afterEach(cleanup);

describe("the @ menu", () => {
  it("shows each match by name and where it is, and chooses on click", () => {
    const onChoose = vi.fn();
    render(<LocaleProvider locale="en"><FileMentionMenu activeIndex={0} listId="m" loading={false} onActivate={() => undefined} onChoose={onChoose}
      suggestions={[{ path: "src/main.rs" }, { path: "docs/menus", directory: true }]} /></LocaleProvider>);
    const options = screen.getAllByRole("option");
    expect(options[0].getAttribute("aria-selected")).toBe("true");
    expect(options[0].textContent).toContain("main.rs");
    expect(options[0].textContent).toContain("src");
    expect(options[1].textContent).toContain("menus/");
    fireEvent.click(options[1]);
    expect(onChoose).toHaveBeenCalledWith({ path: "docs/menus", directory: true });
  });

  it("says when it is looking, and when nothing matches", () => {
    const { rerender } = render(<LocaleProvider locale="zh-Hans"><FileMentionMenu activeIndex={0} listId="m" loading onActivate={() => undefined} onChoose={() => undefined} suggestions={[]} /></LocaleProvider>);
    expect(screen.getByText("正在查找工作区…")).toBeTruthy();
    rerender(<LocaleProvider locale="en"><FileMentionMenu activeIndex={0} listId="m" loading={false} onActivate={() => undefined} onChoose={() => undefined} suggestions={[]} /></LocaleProvider>);
    expect(screen.getByText("No file or folder matches.")).toBeTruthy();
  });
});

// Antigravity's own references beside the files (session.mentions.*).
describe("the @ menu with Antigravity's references", () => {
  const candidates = [
    { kind: "rule" as const, id: "file:///w/.agent/rules/style.md", label: "style.md", description: "House style", oversized: false },
    { kind: "conversation" as const, id: "c1", label: "Login rate limit", stepCount: 1, sizeBytes: 200 * 1024, estimatedTokens: 51_200, oversized: false },
    { kind: "conversation" as const, id: "c2", label: "Long audit", stepCount: 900, sizeBytes: 700 * 1024, estimatedTokens: 179_200, oversized: true },
    { kind: "terminal" as const, id: "p7", label: "dev server", lastCommand: "npm run dev", oversized: false },
  ];

  it("groups them after the files in a fixed order, and moves through them in that order", () => {
    expect(mentionEntries([{ path: "src/main.rs" }], candidates).map((entry) => entry.type === "file" ? entry.suggestion.path : entry.candidate.id))
      .toEqual(["src/main.rs", "c1", "c2", "p7", "file:///w/.agent/rules/style.md"]);
    const onChooseReference = vi.fn();
    render(<LocaleProvider locale="zh-Hans"><FileMentionMenu activeIndex={1} listId="m" loading={false} onActivate={() => undefined} onChoose={() => undefined} onChooseReference={onChooseReference}
      references={{ candidates, loading: false, warnBytes: 128 * 1024, maxBytes: 512 * 1024 }} suggestions={[{ path: "src/main.rs" }]} /></LocaleProvider>);
    expect(screen.getByRole("listbox", { name: "文件和引用" })).toBeTruthy();
    expect(screen.getAllByRole("group").map((group) => document.getElementById(group.getAttribute("aria-labelledby")!)?.firstChild?.textContent)).toEqual(["文件", "历史对话", "终端", "规则"]);
    const options = screen.getAllByRole("option");
    expect(options[1].getAttribute("aria-selected")).toBe("true");
    expect(options[1].textContent).toContain("1 步 · 200 KiB，完整读取约 51,200 tokens");
    // Greyed where it cannot be attached, saying why, and not chosen.
    expect(options[2].getAttribute("aria-disabled")).toBe("true");
    expect(options[2].textContent).toContain("体积过大，无法附加：700 KiB，超过 512 KiB 上限。请先压缩该对话。");
    fireEvent.click(options[2]);
    expect(onChooseReference).not.toHaveBeenCalled();
    expect(options[3].textContent).toContain("npm run dev");
    expect(options[4].textContent).toContain("House style");
    fireEvent.click(options[3]);
    expect(onChooseReference).toHaveBeenCalledWith(candidates[3]);
  });

  it("says nothing matches among the files and the references alike", () => {
    render(<LocaleProvider locale="en"><FileMentionMenu activeIndex={0} listId="m" loading={false} onActivate={() => undefined} onChoose={() => undefined}
      references={{ candidates: [], loading: false }} suggestions={[]} /></LocaleProvider>);
    expect(screen.getByText("No file, conversation, terminal or rule matches.")).toBeTruthy();
  });
});
