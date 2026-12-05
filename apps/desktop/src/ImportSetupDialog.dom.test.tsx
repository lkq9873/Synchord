// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ImportSetupDialog } from "./ImportSetupDialog";
import { LocaleProvider } from "./locale";
import { callAgentd } from "./rpc";

vi.mock("./rpc", () => ({ callAgentd: vi.fn() }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const items = [
  { index: 0, kind: "skills", description: "Migrate skills from ~/.claude/skills to ~/.agents/skills", names: ["release-notes", "changelog"] },
  { index: 1, kind: "agents_md", description: "Migrate /w/CLAUDE.md to /w/AGENTS.md", project: "/w", names: [] },
];

describe("importing Claude Code's setup into Codex", () => {
  it("lists what Codex found, yours and the project's, and imports only what stays chosen", async () => {
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.import.run"
      ? { results: [{ kind: "skills", imported: [{ source: "release-notes", target: "release-notes" }, { source: "changelog" }], failed: [] }] }
      : { items });
    render(<LocaleProvider locale="en"><ImportSetupDialog onClose={() => undefined} sessionId="s" /></LocaleProvider>);
    expect(await screen.findByText("Yours (home folder)")).toBeTruthy();
    expect(screen.getByText("This project (/w)")).toBeTruthy();
    expect(screen.getByText("release-notes, changelog")).toBeTruthy();
    const project = screen.getByRole("checkbox", { name: /Instructions \(CLAUDE\.md → AGENTS\.md\)/ });
    fireEvent.click(project);
    const run = screen.getByRole("button", { name: "Import 1" });
    await act(async () => { fireEvent.click(run); });
    expect(callAgentd).toHaveBeenLastCalledWith("session.import.run", { sessionId: "s", items: [0] });
    expect(screen.getByText("Imported. Codex uses it in conversations started from now on.")).toBeTruthy();
    expect(screen.getByText("Imported: release-notes, changelog")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Close" })).toBeTruthy();
  });

  it("says when there is nothing to import, and what failed", async () => {
    vi.mocked(callAgentd).mockResolvedValueOnce({ items: [] });
    render(<LocaleProvider locale="zh-Hans"><ImportSetupDialog onClose={() => undefined} sessionId="s" /></LocaleProvider>);
    expect(await screen.findByText("Codex 没有找到可导入的 Claude Code 配置。")).toBeTruthy();
    cleanup();
    vi.mocked(callAgentd).mockImplementation(async (method: string) => method === "session.import.run"
      ? { results: [{ kind: "hooks", imported: [], failed: [{ source: "PostToolUse", message: "hooks.json is read-only" }] }] }
      : { items: [{ index: 0, kind: "hooks", description: "Migrate hooks", names: ["PostToolUse"] }] });
    render(<LocaleProvider locale="en"><ImportSetupDialog onClose={() => undefined} sessionId="s" /></LocaleProvider>);
    const run = await screen.findByRole("button", { name: "Import 1" });
    await act(async () => { fireEvent.click(run); });
    expect(screen.getByText("Not imported, PostToolUse: hooks.json is read-only")).toBeTruthy();
  });
});
