// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { TurnChanges } from "./TurnChanges";
import { LocaleProvider } from "./locale";

afterEach(cleanup);
const patch = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n--- old\n+++ changed\n";

describe("TurnChanges", () => {
  it("expands a saved diff on demand and opens the current file through an explicit action", () => {
    const open = vi.fn();
    const { container } = render(<TurnChanges diff={{ text: patch }} workspacePath="/w" onOpenReference={open} />);
    // One line, folded, until it is opened.
    expect(screen.getByText("1 file")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Changes this turn/ }).getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("button", { name: /a.ts/ })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /Changes this turn/ }));
    expect(container.querySelector(".diff-content")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /a.ts/ }));
    expect(container.querySelector(".diff-line.addition")?.textContent).toContain("+++ changed");
    expect(container.querySelector(".diff-line.deletion")?.textContent).toContain("--- old");
    expect(open).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open current file" }));
    expect(open).toHaveBeenCalledWith({ path: "src/a.ts" });
    fireEvent.click(screen.getByRole("button", { name: /Changes this turn/ }));
    expect(container.querySelector(".diff-content")).toBeNull();
  });

  it("counts and lists a file edited twice once, and opens both its patches", () => {
    const part = (path: string, line: string) => `--- a//w/${path}\n+++ b//w/${path}\n@@ -1 +1,2 @@\n same\n+${line}\n`;
    const { container } = render(<TurnChanges diff={{ text: part("notes.py", "first") + part("notes.py", "second") + part("test_notes.py", "third") }} workspacePath="/w" onOpenReference={vi.fn()} />);
    expect(screen.getByText("2 files")).toBeTruthy();
    expect(container.querySelector(".tool-diff-stat")?.textContent).toBe("+3−0");
    fireEvent.click(screen.getByRole("button", { name: /Changes this turn/ }));
    expect([...container.querySelectorAll(".turn-changed-file-name strong")].map((name) => name.textContent)).toEqual(["notes.py", "test_notes.py"]);
    fireEvent.click(container.querySelector<HTMLButtonElement>(".turn-changed-file-row")!);
    expect([...container.querySelectorAll(".diff-line.addition")].map((line) => line.textContent)).toEqual([expect.stringContaining("first"), expect.stringContaining("second")]);
  });

  it("keeps the user's choice to open it through updates and distinguishes empty from partial", () => {
    const view = (text: string, omittedBytes?: number) => <LocaleProvider locale="zh-Hans"><TurnChanges diff={{ text, omittedBytes }} workspacePath="/w" onOpenReference={vi.fn()} /></LocaleProvider>;
    const { rerender, container } = render(view(patch));
    fireEvent.click(screen.getByRole("button", { name: /本轮改动/ }));
    rerender(view(patch + "\n"));
    expect(screen.getByRole("button", { name: /本轮改动/ }).getAttribute("aria-expanded")).toBe("true");
    rerender(view(patch, 100));
    expect(screen.getByText(/仅保留了部分内容/)).toBeTruthy();
    expect(container.querySelector(".tool-diff-stat")).toBeNull();
    rerender(view(""));
    expect(screen.getByText(/已没有剩余改动/)).toBeTruthy();
  });

  it("keeps deleted files and unsupported patches readable without a current-file action", () => {
    render(<TurnChanges diff={{ text: "diff --git a/gone b/gone\ndeleted file mode 100644\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-deleted\n" }} workspacePath="/w" onOpenReference={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: /Changes this turn/ }));
    fireEvent.click(screen.getByRole("button", { name: /gone/ }));
    expect(screen.getByText("-deleted")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Open current file" })).toBeNull();
  });
});
