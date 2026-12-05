import { describe, expect, it } from "vitest";

import { needsDerivedTitle, sessionTitleFromPrompt } from "./sessionTitle";

describe("naming a session after the words that opened it", () => {
  /**
   * Reported from use: three Codex sessions in one workspace were three rows
   * reading "Synchord / Codex". Nothing ever wrote a title -- `record_session`
   * copies the existing one and a new session's is empty -- so the list fell
   * back to the workspace name and the only way to tell them apart was to open
   * each one.
   */
  it("takes the opening line", () => {
    expect(sessionTitleFromPrompt("重构 agentd 的事件日志")).toBe("重构 agentd 的事件日志");
  });

  it("collapses the whitespace a pasted prompt arrives with", () => {
    expect(sessionTitleFromPrompt("  修一下\n\n  这个   bug  ")).toBe("修一下 这个 bug");
    expect(sessionTitleFromPrompt("\n\t\n")).toBe("");
    expect(sessionTitleFromPrompt("")).toBe("");
  });

  it("counts characters rather than bytes, so CJK is not cut mid-glyph", () => {
    // 64 bytes of Chinese is 21 characters; slicing by byte would also split a
    // multi-byte character and leave a replacement glyph in the list.
    const long = "重".repeat(100);
    const title = sessionTitleFromPrompt(long);
    expect([...title]).toHaveLength(64);
    expect(title).not.toContain("�");
  });

  it("keeps an emoji whole", () => {
    const title = sessionTitleFromPrompt("🎉".repeat(80));
    expect([...title]).toHaveLength(64);
  });

  /**
   * Stored long, shown short. The row already ellipsises to whatever the panel
   * is wide enough for, so truncating here would only throw away what
   * transcript search is about to need.
   */
  it("stores more than a row displays", () => {
    const prompt = "a".repeat(200);
    expect(sessionTitleFromPrompt(prompt).length).toBeGreaterThan(30);
  });

  it("uses a slash command like any other opening line", () => {
    // `/context` is what that conversation is about; naming it after the folder
    // it sits in would say less.
    expect(sessionTitleFromPrompt("/context")).toBe("/context");
  });

  it("never renames a session that already has a name", () => {
    expect(needsDerivedTitle("")).toBe(true);
    expect(needsDerivedTitle("   ")).toBe(true);
    expect(needsDerivedTitle(undefined)).toBe(true);
    expect(needsDerivedTitle(null)).toBe(true);
    // Whether the user typed it or an earlier turn derived it: the name is what
    // the conversation opened with, not what was said most recently.
    expect(needsDerivedTitle("我自己起的名字")).toBe(false);
    expect(needsDerivedTitle("重构 agentd 的事件日志")).toBe(false);
  });
});
