// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { ApprovalDetailView } from "./ApprovalDetailView";
import { LocaleProvider } from "./locale";
import type { ApprovalDetail } from "./generated/ApprovalDetail";

afterEach(cleanup);

const view = (detail?: ApprovalDetail, locale?: "zh-Hans") => {
  const card = <ApprovalDetailView agentName="Codex" detail={detail} workspacePath="/repo" />;
  return render(locale ? <LocaleProvider locale={locale}>{card}</LocaleProvider> : card);
};

describe("what the approval dialog shows", () => {
  // A `!` command Synchord runs itself: its own reason in the reader's language, an Agent's in its words.
  it("says Synchord's own reason in the reader's language and keeps an Agent's as it wrote it", () => {
    view({ tool: { type: "command", command: "ls", cwd: "/repo" }, reason: "Synchord runs this command outside the Agent's sandbox." }, "zh-Hans");
    expect(screen.getByText("这条命令由 Synchord 在 Agent 的沙箱之外运行。")).toBeTruthy();
    cleanup();
    view({ tool: { type: "command", command: "ls", cwd: "/repo" }, reason: "Needs network access to fetch crates." }, "zh-Hans");
    expect(screen.getByText("Needs network access to fetch crates.")).toBeTruthy();
  });

  /**
   * The command and its directory are the decision. A command shown without
   * `cwd` cannot distinguish a build inside the user's repository from the same
   * command run over their home directory.
   */
  it("shows the command and the directory it would run in", () => {
    const { container } = view({
      tool: { type: "command", command: "rm -rf build", cwd: "/repo/worktree" },
    });
    expect(container.querySelector(".tool-command")?.textContent).toContain("rm -rf build");
    expect(screen.getByText("In /repo/worktree")).toBeTruthy();
  });

  /**
   * The case this whole slice exists for: a patch approval whose title was the
   * constant "Apply file changes". The files, and the Agent's own diff, are
   * what the user is actually deciding about.
   */
  it("lists the files a patch would change, with the Agent's own diff behind a disclosure", () => {
    const { container } = view({
      tool: {
        type: "file_changes",
        changes: [
          { path: "/repo/src/main.rs", change: "modified", diff: { text: "@@ -1 +1 @@\n-old\n+new\n" } },
          { path: "/repo/notes.md", change: "added" },
        ],
      },
    });
    expect(screen.getByText("src/main.rs")).toBeTruthy();
    expect(screen.getByText("notes.md")).toBeTruthy();
    // jsdom renders a closed `details`' children, so the disclosure state is
    // the attribute, not the presence of the diff.
    const file = container.querySelector<HTMLDetailsElement>(".tool-file");
    expect(file?.open).toBe(false);
    fireEvent.click(screen.getByText("src/main.rs"));
    expect(container.querySelector(".diff-line.addition")?.textContent).toContain("+new");
    // Nothing to navigate to: the dialog is modal and the change has not been
    // made, so the transcript's "Open file" action is absent here.
    expect(screen.queryByRole("button", { name: "Open file" })).toBeNull();
  });

  /**
   * The escalations are the part a title structurally cannot carry, and the
   * part that outlives the single call in front of the user.
   */
  it("names every access the decision would grant beyond this one call", () => {
    view({
      tool: { type: "command", command: "curl https://example.test" },
      reason: "The sandbox blocked the request",
      escalations: [
        { type: "network", host: "example.test", protocol: "https" },
        { type: "network" },
        { type: "file_system", path: "/etc/hosts", write: true },
        { type: "file_system", path: "/var/log/**", write: false },
        { type: "write_root", path: "/repo" },
        { type: "terminal_input" },
      ],
    });
    expect(screen.getByText("Network access to example.test over https")).toBeTruthy();
    expect(screen.getByText("Network access, without naming a host")).toBeTruthy();
    expect(screen.getByText("Write access to /etc/hosts")).toBeTruthy();
    expect(screen.getByText("Read access to /var/log/**")).toBeTruthy();
    expect(screen.getByText("Write access to everything under /repo, for the rest of this session")).toBeTruthy();
    expect(screen.getByText("Input typed into a terminal the Agent already has running")).toBeTruthy();
    expect(screen.getByText("The sandbox blocked the request")).toBeTruthy();
  });

  /**
   * An empty card beside an allow button reads as "nothing to worry about".
   * The absence has to be stated, and stated in the reader's language, because
   * it is the case where they have the least to go on.
   */
  it("says the Agent described nothing rather than showing an empty card", () => {
    const { container } = view(undefined);
    expect(screen.getByText(/Codex did not describe this call beyond its title/)).toBeTruthy();
    expect(container.querySelector(".approval-detail")).toBeNull();

    cleanup();
    view({ escalations: [] });
    expect(screen.getByText(/did not describe this call/)).toBeTruthy();

    // A file-change detail with no files is the same absence wearing a heading.
    cleanup();
    view({ tool: { type: "file_changes", changes: [] } });
    expect(screen.getByText(/did not describe this call/)).toBeTruthy();

    cleanup();
    view(undefined, "zh-Hans");
    expect(screen.getByText(/Codex 除标题外没有说明这次调用/)).toBeTruthy();
  });

  it("translates the granted access, which is the part a reader must not miss", () => {
    view(
      {
        tool: { type: "command", command: "curl https://example.test", cwd: "/repo" },
        escalations: [{ type: "write_root", path: "/repo" }],
      },
      "zh-Hans",
    );
    expect(screen.getByText("在 /repo")).toBeTruthy();
    expect(screen.getByText("在本次会话剩余时间内写入 /repo 下的所有内容")).toBeTruthy();
  });

  /** The remaining shapes still beat a title: an MCP call names its server. */
  it("shows an MCP call's server and arguments, and a plain tool's input", () => {
    const { container } = view({
      tool: { type: "mcp", server: "warehouse", tool: "query", arguments: { text: "{\"sql\":\"select 1\"}" } },
    });
    expect(screen.getByText("warehouse / query")).toBeTruthy();
    expect(container.querySelector(".tool-text pre")?.textContent).toContain("select 1");

    cleanup();
    const plain = view({ tool: { type: "text", input: { text: "{\"url\":\"https://example.test\"}" } } });
    expect(plain.container.querySelector(".tool-text pre")?.textContent).toContain("https://example.test");
  });

  it("keeps incomplete tool input and permission lists visibly incomplete", () => {
    const { container } = view({
      tool: { type: "mcp", server: "fixture", tool: "write", arguments: { text: "partial input", omittedBytes: 2048 } },
      escalations: [{ type: "file_system", path: "/visible", write: true }],
      omittedEscalations: 5,
    });
    expect(container.querySelector(".tool-activity-note")?.textContent).toBe("2.0 KB not shown");
    expect(screen.getByText("5 additional requested access entries are not shown.")).toBeTruthy();

    cleanup();
    view({ omittedEscalations: 3 }, "zh-Hans");
    expect(screen.getByText("另有 3 项请求的权限未显示。")).toBeTruthy();
    expect(screen.queryByText(/除标题外没有说明/)).toBeNull();
  });

  it("preserves terminal input whitespace and reports any omitted bytes", () => {
    const { container } = view({ tool: { type: "text", input: { text: "  yes\n", omittedBytes: 12 } } });
    expect(container.querySelector("pre")?.textContent).toBe("  yes\n");
    expect(container.querySelector(".tool-activity-note")?.textContent).toBe("12 B not shown");
  });
});

describe("a plan to approve", () => {
  it("is shown as written, under its own heading, and is never 'nothing described'", () => {
    view({ plan: "# Fix\n\n- Keep empty lines in `parse()`.", escalations: [] });
    expect(screen.getByRole("region", { name: "The plan" }).querySelector("h1")?.textContent).toBe("Fix");
    expect(screen.getByText("parse()")).toBeTruthy();
    expect(screen.queryByText(/did not describe this call/)).toBeNull();
  });
});

describe("a subagent's request", () => {
  /**
   * An Antigravity subagent works in a conversation of its own and asks for
   * itself, usually after its parent's turn has ended: the card says who asks.
   */
  it("names the subagent that asks, in the reader's language", () => {
    view({ tool: { type: "command", command: "echo hi > sub.txt", cwd: "/repo" }, subagent: "Shell Command Runner", escalations: [] });
    expect(screen.getByText("Subagent · Shell Command Runner")).toBeTruthy();
    cleanup();
    view({ subagent: "Shell Command Runner", escalations: [] }, "zh-Hans");
    // Named even when it described nothing else.
    expect(screen.getByText("子代理 · Shell Command Runner")).toBeTruthy();
    cleanup();
    view({ tool: { type: "command", command: "ls" }, escalations: [] });
    expect(screen.queryByText(/^Subagent/)).toBeNull();
  });
});
