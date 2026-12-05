import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { diffStat, displayCommand, patchFor, TurnTimeline } from "./TurnTimeline";
import { LocaleProvider } from "./locale";
import type { Locale } from "./i18n";
import type { TurnSegment } from "./sessionHydration";

function render(segments: TurnSegment[], locale: Locale = "en") {
  return renderToStaticMarkup(
    <LocaleProvider locale={locale}>
      <TurnTimeline onOpenReference={() => undefined} segments={segments} workspacePath="/w" />
    </LocaleProvider>,
  );
}

const failedCommand: TurnSegment = {
  type: "tool",
  key: "tool:c1",
  tool: {
    id: "c1",
    title: "cargo test",
    status: "failed",
    kind: "execute",
    detail: {
      type: "command",
      command: "cargo test",
      cwd: "/w",
      output: { text: "test result: FAILED", omittedBytes: 2048 },
      exit_code: 101,
      duration_ms: 2500,
    },
  },
};

describe("TurnTimeline", () => {
  it("marks a command running in the background, with Stop for its task", () => {
    const running: TurnSegment = { ...failedCommand, tool: { ...failedCommand.tool, id: "muse-item-1", status: "in_progress", detail: { type: "command", command: "sleep 25", cwd: "/w" } } };
    const html = renderToStaticMarkup(
      <LocaleProvider locale="en">
        <TurnTimeline onOpenReference={() => undefined} segments={[running]} workspacePath="/w"
          taskControls={{ sessionId: "s", backgroundable: new Set(), inBackground: new Map([["muse-item-1", "item-1"]]) }} />
      </LocaleProvider>,
    );
    expect(html).toContain("In the background");
    expect(html).toContain("Stop task");
    expect(html).not.toContain("Run in background");
    // Not in the background: neither.
    const plain = render([running]);
    expect(plain).not.toContain("In the background");
    expect(plain).not.toContain("Stop task");
  });

  it("shows a failed command with its exit code and the output it kept", () => {
    const html = render([failedCommand]);
    expect(html).toContain("Ran");
    expect(html).toContain("cargo test");
    expect(html).toContain("exit 101 · 2.5 s");
    expect(html).toContain("test result: FAILED");
    expect(html).toContain("2.0 KB not shown");
    expect(html).toContain("Failed");
    // The workspace directory is where every command runs; saying so is noise.
    expect(html).not.toContain("in /w");
  });

  it("lists edited files relative to the workspace with their line counts", () => {
    const html = render([{
      type: "tool",
      key: "tool:f1",
      tool: {
        id: "f1",
        title: "lib.rs, new.rs",
        status: "completed",
        kind: "edit",
        detail: {
          type: "file_changes",
          changes: [
            { path: "/w/src/lib.rs", change: "modified", diff: { text: "@@ -1 +1,2 @@\n-a\n+b\n+c\n" } },
            { path: "/w/src/new.rs", change: "added", diff: { text: "fn main() {}\n" } },
          ],
        },
      },
    }]);
    expect(html).toContain("Edited");
    expect(html).toContain("src/lib.rs");
    expect(html).not.toContain("/w/src/lib.rs");
    expect(html).toContain("+3 −1");
    expect(html).toContain("Open file");
  });

  it("draws a plan with its progress and a mark for every entry", () => {
    const html = render([{
      type: "plan",
      key: "plan:2",
      entries: [
        { content: "Read the adapter", status: "completed" },
        { content: "Map the items", status: "in_progress" },
        { content: "Write the tests", status: "pending" },
      ],
    }]);
    expect(html).toContain("1 of 3 done");
    expect(html).toContain("Map the items");
    expect(html.match(/class="state-mark /g)).toHaveLength(3);
  });

  it("renders a tool reported without detail as a plain row", () => {
    const html = render([{ type: "tool", key: "tool:a", tool: { id: "a", title: "Read README.md", status: "completed" } }]);
    expect(html).toContain("Read README.md");
    expect(html).not.toContain("<details");
  });

  it("uses the workbench language", () => {
    expect(render([failedCommand], "zh-Hans")).toContain("已运行");
    expect(render([failedCommand], "ja")).toContain("実行済み");
  });

  it("draws nothing for a reasoning break with no words in it", () => {
    expect(render([{ type: "thought", key: "thought:1", text: "\n\n" }])).toBe("");
  });
});

describe("displayCommand", () => {
  // Verbatim from a Codex 0.153.4 app-server run.
  it("shows what bash ran instead of the wrapper Codex adds", () => {
    expect(displayCommand(String.raw`/bin/bash -lc "python3 -c \"import greet; print(greet.greet('Ada'))\""`))
      .toBe(`python3 -c "import greet; print(greet.greet('Ada'))"`);
    expect(displayCommand(String.raw`/bin/bash -lc "pwd && rg --files -g '"'!*__pycache__*'"' -g '"'!*.pyc'"' && git status --short"`))
      .toBe("pwd && rg --files -g '!*__pycache__*' -g '!*.pyc' && git status --short");
  });

  it("leaves anything that is not one wrapped word alone", () => {
    expect(displayCommand("cargo test -p agentd")).toBe("cargo test -p agentd");
    expect(displayCommand("bash -lc echo hi")).toBe("bash -lc echo hi");
    expect(displayCommand(`bash -lc "unterminated`)).toBe(`bash -lc "unterminated`);
  });

  it("does not claim a duration the Agent did not measure", () => {
    const html = render([{
      type: "tool",
      key: "tool:c2",
      tool: { id: "c2", title: "ls", status: "completed", kind: "execute", detail: { type: "command", command: "ls", exit_code: 0, duration_ms: 0 } },
    }]);
    expect(html).not.toContain("0 ms");
    expect(html).not.toContain("exit 0");
  });
});

describe("patchFor", () => {
  it("turns a whole added file into numbered additions", () => {
    expect(patchFor({ path: "a", change: "added", diff: { text: "x\ny\n" } })).toBe("@@ -0,0 +1,2 @@\n+x\n+y");
  });

  it("turns a whole deleted file into numbered deletions", () => {
    expect(patchFor({ path: "a", change: "deleted", diff: { text: "x\n" } })).toBe("@@ -1,1 +0,0 @@\n-x");
  });

  it("leaves a unified diff alone", () => {
    const diff = "@@ -1 +1 @@\n-a\n+b\n";
    expect(patchFor({ path: "a", change: "added", diff: { text: diff } })).toBe(diff);
  });

  it("has nothing to show without a diff", () => {
    expect(patchFor({ path: "a", change: "modified" })).toBeUndefined();
  });

  it("counts changed lines but not file headers", () => {
    expect(diffStat("--- a/x\n+++ b/x\n@@ -1 +1,2 @@\n-a\n+b\n+c")).toEqual({ added: 2, removed: 1 });
  });
});
