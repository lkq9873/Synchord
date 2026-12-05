// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { LocaleProvider } from "./locale";
import { TurnTimeline } from "./TurnTimeline";
import type { ToolActivity } from "./sessionHydration";

afterEach(cleanup);

const openReference = () => undefined;
const command = (output: string, status: ToolActivity["status"] = "in_progress"): ToolActivity => ({
  id: "cmd", title: "cargo test", kind: "execute", status,
  detail: { type: "command", command: "cargo test", output: { text: output } },
});
const view = (tool: ToolActivity) => <LocaleProvider locale="en"><TurnTimeline
  workspacePath="/w" onOpenReference={openReference} segments={[{ type: "tool", key: "tool:cmd", tool }]}
/></LocaleProvider>;

describe("live command output", () => {
  it("opens a running command and respects collapsing it while output continues", async () => {
    const { container, rerender } = render(view(command("first line")));
    const details = container.querySelector("details")!;
    expect(details.open).toBe(true);
    rerender(view(command("first line\nsecond line")));
    expect(container.querySelector(".tool-text pre")?.textContent).toBe("first line\nsecond line");
    details.open = false;
    fireEvent(details, new Event("toggle"));
    await waitFor(() => expect(details.open).toBe(false));
    rerender(view(command("third line")));
    expect(details.open).toBe(false);
  });

  it("closes a command's output when it ends, unless the reader opened or closed it", async () => {
    const { container, rerender } = render(view(command("working")));
    const details = container.querySelector("details")!;
    expect(details.open).toBe(true);
    rerender(view(command("done", "completed")));
    await waitFor(() => expect(details.open).toBe(false));
    // Closed and opened again by the reader while it ran: it stays open.
    cleanup();
    const again = render(view(command("working")));
    const kept = again.container.querySelector("details")!;
    kept.open = false;
    fireEvent(kept, new Event("toggle"));
    await waitFor(() => expect(kept.open).toBe(false));
    kept.open = true;
    fireEvent(kept, new Event("toggle"));
    await waitFor(() => expect(kept.open).toBe(true));
    again.rerender(view(command("done", "completed")));
    expect(kept.open).toBe(true);
  });

  it("pauses following when the user scrolls back and can resume at the latest output", () => {
    const { container, rerender } = render(view(command("first line")));
    const output = container.querySelector<HTMLPreElement>(".tool-text pre")!;
    Object.defineProperties(output, { scrollHeight: { configurable: true, value: 1000 }, clientHeight: { configurable: true, value: 200 } });
    output.scrollTop = 20;
    fireEvent.scroll(output);
    rerender(view(command("first line\nmore output")));
    expect(output.scrollTop).toBe(20);
    fireEvent.click(screen.getByRole("button", { name: "Follow output" }));
    expect(output.scrollTop).toBe(1000);
    rerender(view(command("last output", "cancelled")));
    expect(screen.getByText("Stopped")).toBeTruthy();
    expect(output.textContent).toBe("last output");
    expect(screen.queryByRole("button", { name: "Follow output" })).toBeNull();
  });

  it("summarizes a classified read while retaining the exact command in its details", () => {
    const tool: ToolActivity = { ...command("contents"), title: "README.md", kind: "read", detail: {
      type: "command", command: "cat README.md", output: { text: "contents" },
    } };
    const { container } = render(view(tool));
    expect(container.querySelector("summary")?.textContent).toContain("ReadingREADME.md");
    expect(container.querySelector(".tool-command")?.textContent).toContain("cat README.md");
    expect(container.querySelector("details")?.open).toBe(false);
  });
});
