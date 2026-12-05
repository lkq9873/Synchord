// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "./locale";
import type { ToolActivity, TurnSegment } from "./sessionHydration";
import { TurnTimeline } from "./TurnTimeline";
import type { TranscriptView } from "./desktopSettings";
import { TranscriptViewContext } from "./transcriptViews";

afterEach(cleanup);
const openReference = () => undefined;
const call = (id: string, kind: ToolActivity["kind"], status: ToolActivity["status"] = "completed", output = `output ${id}`): TurnSegment => ({
  type: "tool", key: `tool:${id}`, tool: { id, title: id, kind, status,
    detail: { type: "command", command: `command ${id}`, output: { text: output }, exit_code: status === "failed" ? 2 : undefined },
  },
});
const view = (segments: TurnSegment[], locale: "en" | "zh-Hans" | "ja" = "en") => <LocaleProvider locale={locale}>
  <TurnTimeline segments={segments} onOpenReference={openReference} workspacePath="/w" />
</LocaleProvider>;
const toggleDetail = (detail: HTMLDetailsElement, open: boolean) => {
  detail.open = open;
  fireEvent(detail, new Event("toggle"));
};

describe("a run of an Agent's steps", () => {
  // A run was spread out without having been pressed.
  // A command's output opens by itself while it runs, and the browser reports
  // that opening like any other; it is not the reader opening the run.
  it("stays folded when it grew around a command whose output had opened by itself", () => {
    const { rerender } = render(view([call("a", "execute", "in_progress")]));
    const lone = document.querySelector("details.tool-activity") as HTMLDetailsElement;
    expect(lone.open).toBe(true);
    fireEvent(lone, new Event("toggle"));
    rerender(view([call("a", "execute"), call("b", "read")]));
    expect(document.querySelector(".tool-exploration-row")!.getAttribute("aria-expanded")).toBe("false");
    expect((document.querySelector(".tool-exploration-body") as HTMLElement).hidden).toBe(true);
  });

  it("stays open when the reader had opened its one step before it grew", () => {
    const { rerender } = render(view([call("a", "execute")]));
    const lone = document.querySelector("details.tool-activity") as HTMLDetailsElement;
    expect(lone.open).toBe(false);
    toggleDetail(lone, true);
    rerender(view([call("a", "execute"), call("b", "read")]));
    expect(document.querySelector(".tool-exploration-row")!.getAttribute("aria-expanded")).toBe("true");
  });

  // A row for each command is long. A run of steps is
  // one row that opens; thinking that follows steps begins the next run and
  // captions it (a quiet Agent's whole turn was one row).
  it("is one row for the steps after each thing the Agent said or thought", () => {
    const thought: TurnSegment = { type: "thought", key: "thought", text: "**Check the assumptions.**\n\nThe README names a script." };
    const segments: TurnSegment[] = [
      thought, call("git status", "execute"), call("README.md", "read"), call("needle", "search"), { ...thought, key: "thought-2", text: "Now the edits." },
      call("src/a.ts", "edit"),
      { type: "text", key: "text", text: "Now the next part." },
      call("lookup", "mcp"), call("worker", "agent"), call("odd", undefined),
      { type: "plan", key: "plan", entries: [{ content: "Inspect", status: "completed" }] },
      call("alone", "execute"),
      { type: "notice", key: "notice", level: "info", text: "A notice." },
      { ...thought, key: "thought-3" },
    ];
    const { container } = render(view(segments));
    expect(Array.from(container.children).map((node) => node.className)).toEqual([
      "tool-exploration", "tool-exploration", "rich-message", "tool-exploration", "turn-plan", "tool-exploration", "turn-notice", "tool-exploration",
    ].map((name) => expect.stringContaining(name.split(" ")[0])));
    // Three runs fold, one of them a single step with its thinking; a step
    // alone, and thinking alone, are their own rows. Each row is what was
    // done, in Claude Code's desktop look.
    const rows = screen.getAllByRole("button").filter((button) => button.className === "tool-exploration-row");
    expect(rows.map((row) => row.getAttribute("aria-label"))).toEqual([
      "1 read · 1 search · 1 command, Completed",
      "1 edit, Completed",
      "1 MCP call · 1 subagent · 1 other step, Completed",
    ]);
    expect(rows[0].querySelector(".tool-exploration-label")?.textContent).toBe("1 read · 1 search · 1 command");
    expect(Array.from(container.querySelectorAll(".tool-exploration")).map((node) => node.getAttribute("data-grouped"))).toEqual(["true", "true", "true", "false", "false"]);
    // The thinking a run began with is one quiet line above its row, naming
    // it and saying its first words (D); a run that began with a
    // step has none.
    const runs = rows.map((row) => row.parentElement!);
    expect(Array.from(runs[0].children).map((node) => node.className.split(" ")[0])).toEqual(["quiet-thought", "tool-exploration-row", "tool-exploration-body"]);
    expect(runs[0].querySelector(".quiet-thought-line")?.textContent).toBe("ThinkingCheck the assumptions.");
    expect(runs[0].querySelector(".quiet-thought-body")).toBeNull();
    expect(runs[1].querySelector(".quiet-thought-line")?.textContent).toBe("ThinkingNow the edits.");
    expect(runs[2].querySelector(".quiet-thought")).toBeNull();
    // Folded, its steps are there to open, in order; open, the run says so
    // (its thinking is then shown whole rather than its first lines).
    const first = document.getElementById(rows[0].getAttribute("aria-controls")!)!;
    expect(first.hidden).toBe(true);
    expect(runs[0].getAttribute("data-open")).toBe("false");
    expect(Array.from(first.children).map((node) => node.className.split(" ")[0])).toEqual(["tool-activity", "tool-activity", "tool-activity"]);
    fireEvent.click(rows[0]);
    expect(first.hidden).toBe(false);
    expect(runs[0].getAttribute("data-open")).toBe("true");
    // Thinking alone is the same line, of its own.
    expect(container.lastElementChild?.querySelector(".quiet-thought-line")?.textContent).toBe("ThinkingCheck the assumptions.");
  });

  // E after Claude desktop: a thought is
  // its first words on one line, with no label to see (one for a screen
  // reader); opened, the whole replaces the line, and folds back to it.
  it("opens a thought whole in place of its line, and folds it back", () => {
    const { container } = render(view([
      { type: "thought", key: "headed", text: "**Checking the build**\n\nThe script runs before the tests." },
      { type: "text", key: "said", text: "Done." },
      { type: "thought", key: "plain", text: "The push path validates the reviewed revision. Then the tests." },
    ]));
    const [headed, plain] = Array.from(container.querySelectorAll<HTMLButtonElement>(".quiet-thought-line"));
    expect(headed.textContent).toBe("ThinkingChecking the build");
    expect(headed.querySelector(".visually-hidden")?.textContent).toBe("Thinking");
    expect(plain.textContent).toBe("ThinkingThe push path validates the reviewed revision. Then the tests.");
    fireEvent.click(headed);
    const opened = container.querySelector('.quiet-thought[data-open="true"]')!;
    expect(opened.querySelector(".quiet-thought-body")?.textContent?.replace(/\s+/g, " ")).toBe("Checking the build The script runs before the tests.");
    expect(opened.querySelector(".quiet-thought-line")).toBeNull();
    const fold = opened.querySelector<HTMLButtonElement>(".quiet-thought-fold")!;
    expect(fold.getAttribute("aria-expanded")).toBe("true");
    expect(fold.getAttribute("aria-label")).toBe("Thinking");
    fireEvent.click(fold);
    expect(container.querySelector('.quiet-thought[data-open="true"]')).toBeNull();
    expect(container.querySelectorAll(".quiet-thought-line")).toHaveLength(2);
  });

  // Going to the chevron at the far right each time was too much.
  describe("an opened thought folding back from anywhere on it", () => {
    const opened = (text: string) => {
      const rendered = render(view([{ type: "thought", key: "t", text }]));
      fireEvent.click(rendered.container.querySelector(".quiet-thought-line")!);
      return { ...rendered, body: rendered.container.querySelector<HTMLElement>(".quiet-thought-body p")! };
    };
    const isOpen = () => document.querySelector('.quiet-thought[data-open="true"]') !== null;
    const wait = () => act(() => { vi.advanceTimersByTime(300); });
    afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

    it("folds from a click on its words", () => {
      vi.useFakeTimers();
      const { body } = opened("The push path validates the revision.");
      fireEvent.mouseDown(body, { detail: 1 });
      fireEvent.click(body, { detail: 1 });
      wait();
      expect(isOpen()).toBe(false);
      expect(document.querySelector(".quiet-thought-line")).not.toBeNull();
    });

    it("leaves a link on it to the link", () => {
      vi.useFakeTimers();
      const { container } = opened("See [the guide](https://example.com/guide) first.");
      const link = container.querySelector<HTMLAnchorElement>(".quiet-thought-body a")!;
      link.addEventListener("click", (event) => event.preventDefault());
      fireEvent.click(link, { detail: 1 });
      wait();
      expect(isOpen()).toBe(true);
    });

    it("stays open for a double click, which selects a word", () => {
      vi.useFakeTimers();
      const { body } = opened("The push path validates the revision.");
      fireEvent.mouseDown(body, { detail: 1 });
      fireEvent.click(body, { detail: 1 });
      fireEvent.mouseDown(body, { detail: 2 });
      fireEvent.click(body, { detail: 2 });
      wait();
      expect(isOpen()).toBe(true);
    });

    it("stays open when text was selected, and for the click that clears a selection", () => {
      vi.useFakeTimers();
      const { body } = opened("The push path validates the revision.");
      const selection = vi.spyOn(window, "getSelection").mockReturnValue({ isCollapsed: false } as Selection);
      fireEvent.mouseDown(body, { detail: 1 });
      fireEvent.click(body, { detail: 1 });
      wait();
      expect(isOpen()).toBe(true);
      // Pressed while the words were selected; the press itself cleared them.
      fireEvent.mouseDown(body, { detail: 1 });
      selection.mockReturnValue({ isCollapsed: true } as Selection);
      fireEvent.click(body, { detail: 1 });
      wait();
      expect(isOpen()).toBe(true);
      // The next click is only a click.
      fireEvent.mouseDown(body, { detail: 1 });
      fireEvent.click(body, { detail: 1 });
      wait();
      expect(isOpen()).toBe(false);
    });

    it("brings the reader to its line when it began above the view", () => {
      const { container } = render(<div className="conversation-scroll" style={{ scrollPaddingTop: "24px" }}>{view([{ type: "thought", key: "t", text: "A long thought." }])}</div>);
      fireEvent.click(container.querySelector(".quiet-thought-line")!);
      const scroller = container.querySelector<HTMLElement>(".conversation-scroll")!;
      scroller.scrollTop = 1000;
      vi.spyOn(scroller, "getBoundingClientRect").mockReturnValue({ top: 100 } as DOMRect);
      vi.spyOn(container.querySelector('.quiet-thought[data-open="true"]')!, "getBoundingClientRect").mockReturnValue({ top: -300 } as DOMRect);
      fireEvent.click(container.querySelector(".quiet-thought-fold")!);
      expect(isOpen()).toBe(false);
      // 400 above the scroller's top, and its 24 of padding kept clear.
      expect(scroller.scrollTop).toBe(1000 - 400 - 24);
    });

    it("leaves the view where it is when its line is in sight", () => {
      const { container } = render(<div className="conversation-scroll" style={{ scrollPaddingTop: "24px" }}>{view([{ type: "thought", key: "t", text: "A short thought." }])}</div>);
      fireEvent.click(container.querySelector(".quiet-thought-line")!);
      const scroller = container.querySelector<HTMLElement>(".conversation-scroll")!;
      scroller.scrollTop = 1000;
      vi.spyOn(scroller, "getBoundingClientRect").mockReturnValue({ top: 100 } as DOMRect);
      vi.spyOn(container.querySelector('.quiet-thought[data-open="true"]')!, "getBoundingClientRect").mockReturnValue({ top: 300 } as DOMRect);
      fireEvent.click(container.querySelector(".quiet-thought-fold")!);
      expect(scroller.scrollTop).toBe(1000);
    });
  });

  // The row names the command itself, not its transport's title for it
  // (Claude Code's "Bash: …", Grok Build's "Execute `…`").
  it("names the step at work, its thinking above, while one runs", () => {
    const thought: TurnSegment = { type: "thought", key: "thought", text: "Verifying the documented commands against the scripts." };
    const { rerender } = render(view([thought, call("README.md", "read"), call("cargo test", "execute", "in_progress")]));
    const row = screen.getByRole("button", { name: "command cargo test (1 read · 1 command), Running" });
    expect(row.querySelector(".tool-exploration-label")?.textContent).toBe("command cargo test");
    expect(row.querySelector(".tool-exploration-label")?.getAttribute("data-code")).toBe("true");
    expect(row.querySelector(".tool-exploration-step")?.textContent).toBe("step 2");
    expect(row.parentElement!.querySelector(".quiet-thought-line")?.textContent).toBe("ThinkingVerifying the documented commands against the scripts.");
    rerender(view([thought, call("README.md", "read"), call("cargo test", "execute")]));
    expect(row.querySelector(".tool-exploration-label")?.textContent).toBe("1 read · 1 command");
    expect(row.querySelector(".tool-exploration-label")?.getAttribute("data-code")).toBe("false");
  });

  it("is the step at work while one runs, then what was done", () => {
    const before = [call("git status", "execute"), call("README.md", "read")];
    const { rerender } = render(view([...before, call("cargo test", "execute", "in_progress")]));
    const row = screen.getByRole("button", { name: "command cargo test (1 read · 2 commands), Running" });
    expect(row.querySelector(".tool-exploration-label")?.textContent).toBe("command cargo test");
    expect(row.querySelector(".tool-exploration-step")?.textContent).toBe("step 3");
    rerender(view([...before, call("cargo test", "execute", "failed")]));
    expect(screen.getByRole("button", { name: "1 read · 2 commands, 1 failed, Failed" })).toBe(row);
    expect(row.querySelector(".tool-exploration-step")).toBeNull();
  });

  it("leaves a row that shows something itself in the open", () => {
    const picture = { type: "tool", key: "tool:img", tool: { id: "img", title: "A picture", kind: "other", status: "completed",
      detail: { type: "generated_media", media: [] } } } as unknown as TurnSegment;
    const { container } = render(view([call("a", "execute"), call("b", "execute"), picture, call("c", "execute"), call("d", "execute")]));
    expect(screen.getAllByRole("button").filter((button) => button.className === "tool-exploration-row")).toHaveLength(2);
    expect(Array.from(container.children).map((node) => node.className.split(" ")[0])[0]).toBe("tool-exploration");
    expect(container.children).toHaveLength(3);
  });

  it.each([true, false])("keeps a single call's disclosure choice (%s) when adjacent calls arrive", async (open) => {
    const { container, rerender } = render(view([call("README.md", "read")]));
    expect(screen.queryByRole("button")).toBeNull();
    const detail = container.querySelector("details")!;
    toggleDetail(detail, true);
    await waitFor(() => expect(detail.open).toBe(true));
    if (!open) {
      toggleDetail(detail, false);
      await waitFor(() => expect(detail.open).toBe(false));
    }
    rerender(view([call("README.md", "read"), call("greet", "search", "in_progress")]));
    expect(screen.getByRole("button", { name: "greet (1 read · 1 search), Running" }).getAttribute("aria-expanded")).toBe(String(open));
    expect(container.querySelector("details")).toBe(detail);
    expect(detail.open).toBe(open);
  });

  it("retains group and individual disclosure choices while calls and outputs update", async () => {
    const initial = [call("README.md", "read"), call("greet", "search", "in_progress")];
    const { container, rerender } = render(view(initial));
    const user = userEvent.setup();
    const button = screen.getByRole("button", { name: "greet (1 read · 1 search), Running" });
    const body = document.getElementById(button.getAttribute("aria-controls")!)!;
    expect(body.hidden).toBe(true);
    await user.tab();
    expect(document.activeElement).toBe(button);
    await user.keyboard("{Enter}");
    expect(body.hidden).toBe(false);
    const detail = container.querySelectorAll("details")[1];
    toggleDetail(detail, true);
    await waitFor(() => expect(detail.open).toBe(true));
    rerender(view([...initial, call("guide.md", "read", "pending")]));
    expect(button.getAttribute("aria-expanded")).toBe("true");
    await user.click(button);
    rerender(view([initial[0], call("greet", "search", "completed", "final output"), call("guide.md", "read")]));
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(body.hidden).toBe(true);
    await user.click(button);
    expect(container.querySelectorAll("details")[1]).toBe(detail);
    expect(detail.open).toBe(true);
    expect(detail.querySelector(".tool-text pre")?.textContent).toBe("final output");
  });

  it("shows failure and cancellation counts even while a later call is running", () => {
    const calls = [call("missing.md", "read", "failed", "Permission denied"), call("cancelled", "search", "cancelled")];
    const { container, rerender } = render(view([...calls, call("another.md", "read", "in_progress")]));
    const button = screen.getByRole("button", { name: "another.md (2 reads · 1 search), 1 failed · 1 cancelled, Running" });
    expect(button.getAttribute("aria-expanded")).toBe("false");
    rerender(view([...calls, call("another.md", "read")]));
    expect(screen.getByRole("button", { name: /1 failed · 1 cancelled, Failed/ })).toBe(button);
    fireEvent.click(button);
    const failure = container.querySelector<HTMLDetailsElement>('details[data-status="failed"]')!;
    toggleDetail(failure, true);
    expect(failure.textContent).toContain("exit 2");
    expect(failure.querySelector(".tool-text pre")?.textContent).toBe("Permission denied");
  });

  it.each(["pending", "cancelled", "completed"] as const)("does not label a %s group as running", (status) => {
    const { container } = render(view([call("a", "search", status), call("b", "search", status)]));
    expect(container.querySelector(".tool-exploration")?.getAttribute("data-status")).toBe(status);
    expect(screen.getByRole("button").textContent).toContain("2 searches");
  });

  it.each([
    ["en", "2 reads · 1 search"], ["zh-Hans", "读取 2 次 · 搜索 1 次"], ["ja", "読み取り 2 回 · 検索 1 回"],
  ] as const)("localizes invocation counts in %s without inventing file totals", (locale, label) => {
    render(view([call("a.ts, b.ts, +3", "read"), call("directory", "read"), call("pattern", "search")], locale));
    expect(screen.getByRole("button").textContent).toContain(label);
  });
});

describe("a step's own words", () => {
  const described = (id: string, description: string | undefined, status: ToolActivity["status"] = "completed"): TurnSegment => ({
    type: "tool", key: `tool:${id}`, tool: { id, title: `Bash: ${id}`, kind: "execute", status,
      detail: { type: "command", command: id, description, output: { text: "ok" } } },
  });

  // Claude Code and Grok Build write what each command is for; their own
  // desktops show that sentence and keep the command for when it is opened.
  it("says what the Agent said a command is for, and keeps the command to read and copy", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { container } = render(view([described("cargo test -p agentd", "Run the service's tests")]));
    const subject = container.querySelector(".tool-activity-subject")!;
    expect(subject.textContent).toBe("Run the service's tests");
    expect(subject.getAttribute("data-code")).toBe("false");
    const step = container.querySelector("details.tool-activity") as HTMLDetailsElement;
    toggleDetail(step, true);
    expect(step.querySelector(".tool-command")?.textContent).toBe("$ cargo test -p agentd");
    fireEvent.click(screen.getByRole("button", { name: "Copy command" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Copied" })).toBeTruthy());
    expect(writeText).toHaveBeenCalledWith("cargo test -p agentd");
  });

  // Codex's commands were coloured on the row and again
  // below it. Quiet while closed; open, the row is the whole command in
  // colour with its copy button, and the command is not drawn twice.
  it("is the command, as code, where the Agent said nothing of it: quiet closed, in colour once open, once", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { container } = render(view([described("git status --short", undefined)]));
    const subject = () => container.querySelector(".tool-activity-subject")!;
    expect(subject().textContent).toBe("git status --short");
    expect(subject().getAttribute("data-code")).toBe("true");
    expect(subject().querySelector(".cmd-name")).toBeNull();
    const step = container.querySelector("details.tool-activity") as HTMLDetailsElement;
    toggleDetail(step, true);
    expect(subject().textContent).toBe("git status --short");
    expect(subject().querySelector(".cmd-name")?.textContent).toBe("git");
    expect(subject().querySelector(".cmd-flag")?.textContent).toBe("--short");
    expect(step.querySelector(".tool-command")).toBeNull();
    expect(step.querySelector(".tool-text pre")?.textContent).toBe("ok");
    fireEvent.click(screen.getByRole("button", { name: "Copy command" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("git status --short"));
    // Copying is not a press that closes the step.
    expect(step.open).toBe(true);
  });

  it("names the step at work by the Agent's sentence while it runs", () => {
    render(view([described("cargo fmt --check", "Check the formatting"), described("cargo test", "Run the tests", "in_progress")]));
    const row = screen.getByRole("button", { name: "Run the tests (2 commands), Running" });
    expect(row.querySelector(".tool-exploration-label")?.getAttribute("data-code")).toBe("false");
  });

  // What went well needs no mark; what did not keeps one.
  it("marks only the steps and runs that did not simply finish", () => {
    const { container, rerender } = render(view([described("a", "First"), described("b", "Second")]));
    expect(container.querySelector(".tool-activity-status")).toBeNull();
    rerender(view([described("a", "First"), described("b", "Second", "failed")]));
    expect(container.querySelector(".tool-exploration-row .tool-activity-status")).toBeTruthy();
    expect(container.querySelectorAll(".tool-exploration-body .tool-activity-status")).toHaveLength(1);
  });
});

describe("a turn's plan", () => {
  it("shows a dropped item as dropped, counted apart from those done", () => {
    const { container } = render(view([{ type: "plan", key: "plan", entries: [
      { content: "Read the parser", status: "completed" },
      { content: "Fix the bug", status: "in_progress" },
      { content: "Rewrite it in Go", status: "cancelled" },
    ] }]));
    const dropped = container.querySelector(".plan-entry.cancelled")!;
    expect(dropped.textContent).toContain("Rewrite it in Go");
    expect(dropped.querySelector(".plan-entry-mark")!.getAttribute("title")).toBe("Dropped");
    expect(dropped.querySelector(".state-mark.cancelled")).toBeTruthy();
    expect(screen.getByText("1 of 3 done")).toBeTruthy();
  });

  // Antigravity's own progress list: a step it tried and could not do.
  it("shows a failed item as failed, apart from those dropped", () => {
    const { container } = render(view([{ type: "plan", key: "plan", explanation: "Running the tests", entries: [
      { content: "Read a.txt", status: "completed" },
      { content: "Run the tests", status: "failed" },
    ] }]));
    const failed = container.querySelector(".plan-entry.failed")!;
    expect(failed.textContent).toContain("Run the tests");
    expect(failed.querySelector(".plan-entry-mark")!.getAttribute("title")).toBe("Failed");
    expect(failed.querySelector(".state-mark.failed")).toBeTruthy();
    expect(screen.getByText("1 of 2 done")).toBeTruthy();
    expect(screen.getByText("Running the tests")).toBeTruthy();
  });
});


// Opus can think for minutes with its words withheld, and the running turn
// showed nothing.
describe("thinking without its words", () => {
  const thought = (key: string, text = ""): TurnSegment => ({ type: "thought", key, text });
  it("says a running turn is thinking, and for how long, while its words are withheld", () => {
    vi.useFakeTimers();
    try {
      render(<LocaleProvider locale="zh-Hans"><TurnTimeline running segments={[call("a", "read"), thought("thought:9")]} onOpenReference={openReference} workspacePath="/w" /></LocaleProvider>);
      expect(screen.getByRole("status").textContent).toBe("思考中…");
      act(() => { vi.advanceTimersByTime(3 * 60_000); });
      expect(screen.getByRole("status").textContent).toBe("思考中 · 已 3 分钟");
    } finally { vi.useRealTimers(); }
  });

  it("draws no line for an ended turn's withheld thinking, nor one with nothing to open", () => {
    render(view([thought("thought:1"), call("a", "read"), { type: "text", key: "text:3", text: "Done." }]));
    expect(document.querySelector(".quiet-thought")).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
  });
});

// The transcript views (after Claude desktop's Normal, Thinking
// and Verbose): how much of the work shows, from Settings › Appearance or a
// conversation's own menu, through the window's context.
describe("the transcript view", () => {
  const segments: TurnSegment[] = [
    { type: "thought", key: "thought:1", text: "**Checking the build**\n\n**Reading the log**" },
    call("git status", "execute"), call("README.md", "read"),
    { type: "text", key: "text:1", text: "Done." },
  ];
  const within = (shown: TranscriptView) => <TranscriptViewContext.Provider value={shown}>{view(segments)}</TranscriptViewContext.Provider>;
  const runRow = () => screen.getByRole("button", { name: "1 read · 1 command, Completed" });

  it("hides the thinking in Normal, the steps folded and the answer whole", () => {
    const { container } = render(within("normal"));
    expect(container.querySelector(".quiet-thought")).toBeNull();
    expect(runRow().getAttribute("aria-expanded")).toBe("false");
    expect(screen.getByText("Done.")).toBeTruthy();
  });

  it("opens every thought and run of steps in Verbose, and folds them for Thinking", () => {
    const { container, rerender } = render(within("verbose"));
    // Codex's headings alone read as plain lines.
    expect(container.querySelector(".quiet-thought-body")?.textContent?.replace(/\s+/g, " ")).toBe("Checking the build Reading the log");
    expect(container.querySelector(".quiet-thought-body strong")).toBeNull();
    expect(runRow().getAttribute("aria-expanded")).toBe("true");
    rerender(within("thinking"));
    expect(container.querySelector(".quiet-thought-body")).toBeNull();
    expect(container.querySelector(".quiet-thought-line")?.textContent).toBe("ThinkingChecking the build");
    expect(runRow().getAttribute("aria-expanded")).toBe("false");
  });

  it("is the thinking view where none is given", () => {
    const { container } = render(view(segments));
    expect(container.querySelector(".quiet-thought-line")?.textContent).toBe("ThinkingChecking the build");
    expect(container.querySelector(".quiet-thought-body")).toBeNull();
  });
});
