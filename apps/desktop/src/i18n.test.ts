// @vitest-environment jsdom
import { describe, expect, it } from "vitest";

import { LOCALES, localeName, uiText, uiTextFor, type Locale } from "./i18n";
import { WEB_APPS } from "./webAppCatalog";

describe("UI text resources", () => {
  it("keeps workflow copy in the resource layer without translating native values", () => {
    expect(uiText.fanout.impactCount(3)).toBe(
      "3 Agents answering at once · 3 requests",
    );
    expect(uiText.git.confirmOperation("stage")).toBe("Confirm stage");
    expect(uiText.git.mutationLabel("restore_worktree")).toBe("discard working-tree changes");
    expect(uiText.worktrees.primaryNote("/work/main")).toContain("/work/main");
    expect(uiText.sequential.saveRecipe).toBe("Save recipe");
    expect(uiText.fanout.saveWorkflow).toBe("Save group");
    expect(JSON.stringify(uiText)).not.toContain(
      "dangerously-skip-permissions",
    );
  });

  it("adds Simplified Chinese product copy while keeping native Git and command tokens exact", () => {
    const zh = uiTextFor("zh-Hans");
    expect(zh.sequential.saveRecipe).toBe("保存配方");
    expect(zh.fanout.saveWorkflow).toBe("保存组合");
    expect(zh.connection.connect).toContain("WSL");
    expect(zh.customization.showCompanion).toContain("桌宠");
    expect(zh.settings.themeSurfaces).toBe("界面");
    expect(zh.customization.skinNames.cloud).toBe("云白");
    expect(zh.settings.resetFonts).toBe("恢复默认字体");
    // `desktopWorkbench` was the rail brand block's subtitle, dropped with the
    // block itself and deleted with the shipped shell.
    expect(zh.workbench.turn(2)).toBe("第 2 轮");
    expect(zh.workbench.antigravityAcpOwner).toContain("官方 ACP");
    expect(zh.worktrees.deleteBranch).toContain("git branch -d");
    expect(zh.worktrees.branchPlaceholder).toBe("synchord/my-task");
    expect(zh.git.mutationLabel("restore_worktree")).not.toBe(uiText.git.mutationLabel("restore_worktree"));
    expect(JSON.stringify(zh)).not.toContain("dangerously-skip-permissions");
  });
});

describe("Japanese product copy", () => {
  const ja = uiTextFor("ja");

  it("translates the surfaces a reader meets first", () => {
    expect(ja.settings.title).toBe("設定");
    expect(ja.settings.general).toBe("一般");
    expect(ja.workbench.newSession).toBe("新規セッション");
    expect(ja.workbench.permissionMode).toBe("承認モード");
    expect(ja.customization.language).toBe("言語");
    expect(ja.workbench.turn(2)).toBe("ターン 2");
    expect(ja.fanout.impactCount(3)).toContain("3");
  });

  it("keeps native commands, product names and paths exact", () => {
    // What the Agent actually types must not be translated.
    expect(ja.worktrees.deleteBranch).toContain("git branch -d");
    expect(ja.worktrees.branchPlaceholder).toBe("synchord/my-task");
    expect(ja.connection.connect).toContain("WSL");
    expect(ja.connection.agentdPath).toContain("agentd");
    expect(JSON.stringify(ja)).not.toContain("dangerously-skip-permissions");
  });

  it("carries the safety copy, not just the easy labels", () => {
    // The Bypass dialog is the most consequential text in the product. A locale
    // that ships with it still in English is worse than no locale at all.
    for (const text of [ja.workbench.bypassTitle, ja.workbench.bypassBody, ja.recovery.replaceConsequence]) {
      expect(text).toMatch(/[\u3040-\u30ff\u4e00-\u9fff]/);
    }
    // And it names the boundary rather than a vendor, like the other locales.
    expect(ja.workbench.bypassBody).not.toContain("Claude");
  });

  /**
   * The type makes `ja` complete; it does not make it translated. A locale
   * built by copying `en` and editing half of it typechecks perfectly.
   *
   * So this counts the leaves that are still byte-identical to English and
   * pins the list. Every name below is deliberate: an empty string, a product
   * term an earlier decision keeps exact, a literal path, and the three language names, which
   * are written in their own script in every locale.
   */
  it("has no leaf left in English by accident", () => {
    const leaves = (value: unknown, path = "", out: [string, string][] = []): [string, string][] => {
      for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
        if (typeof entry === "string") out.push([`${path}${key}`, entry]);
        else if (entry && typeof entry === "object") leaves(entry, `${path}${key}.`, out);
      }
      return out;
    };
    const english = new Map(leaves(uiText));
    const identical = leaves(ja).filter(([key, text]) => english.get(key) === text).map(([key]) => key);
    expect(leaves(ja).length).toBeGreaterThan(500);
    expect(identical.sort()).toEqual([
      // Muse Code's own name for its setting, kept as the reasoning tiers are.
      "agentOwnSettings.contributor",
      "agentOwnSettings.contributorNote",
      // Claude Code by its name, above its purge's question.
      "claudePurge.kicker",
      // The Agents an import reads from, by their own names in any language.
      "configImport.sources.claude_code",
      "configImport.sources.codex",
      "configImport.sources.cursor",
      "configImport.sources.gemini",
      "customization.chinese",
      "customization.english",
      // Git's own name, the General section's card for its hooks.
      "customization.git",
      "customization.japanese",
      // Who said a found line: the product term, as `workbench.agent`.
      "find.agent",
      // Antigravity's language server, by the vendor's name in any language.
      // Product/source labels are shared across locales.
      "nativeHistory.cliSource",
      "nativeHistory.rowSources.cli",
      "nativeHistory.rowSources.ide",
      "nativeHistory.rowSources.server",
      // An example folder, written as a path in any language.
      "permissionRules.folders.placeholder",
      // An example rule, written as Claude Code reads it in any language.
      "permissionRules.placeholder",
      // The product term, as `workbench.agent`.
      "phone.create.agent",
      // A command, written the same in any language.
      "projectWorktrees.setupPlaceholder",
      // The product term, as `workbench.agent`.
      "scheduled.agent",
      "sessionState.idle",
      // A website's name, written the same in any language.
      "toolsExtensions.entryScopes.claudeai",
      // A URL is written the same in Japanese.
      "toolsExtensions.mcpAdd.url",
      "workbench.agent",
      // Muse Code's Contributor, its own name beside it in the Agent menu, as agentOwnSettings.contributor.
      "workbench.contributor",
      "workbench.contributorOnChosen",
      // Same reason as `workbench.agent`: the product term stays exact.
      "workbench.groupAgent",
      "worktrees.branchPlaceholder",
    ]);
  });
});

describe("the language picker", () => {
  it("names every locale it offers, in the language being read", () => {
    // The picker used a ternary over one locale, which quietly meant "anything
    // that is not Chinese is English". Japanese would have been listed as
    // English while selecting it worked.
    for (const locale of LOCALES) {
      const names = LOCALES.map((item) => localeName(item, uiTextFor(locale).customization));
      expect(new Set(names).size, `${locale} does not give every locale its own name`).toBe(LOCALES.length);
    }
  });

  it("resolves every locale to its own resources", () => {
    const titles = LOCALES.map((locale: Locale) => uiTextFor(locale).settings.title);
    expect(new Set(titles).size).toBe(LOCALES.length);
  });
});

describe("the panel's tabs", () => {
  /**
   * The Code/Chat switch and its separate web-app window are gone: the
   * vendors' web apps are panel tabs, offered by a new tab -- as its first
   * bookmarks since 2026-10-14, no longer called web apps. What a reader
   * needs is to know what a new tab is and who reaches these pages.
   */
  it("names a new tab and says who can use its bookmarks' pages, in every language", () => {
    for (const locale of LOCALES) {
      const text = uiTextFor(locale).tabs;
      expect(text.newTab.length).toBeGreaterThan(0);
      expect(text.newTabHint).toContain("Ctrl+Shift+B");
      expect(text.bookmarksNote).toMatch(/Agent/);
      // The five web apps are bookmarks like any other now: the note names none.
      for (const app of WEB_APPS) expect(text.bookmarksNote).not.toContain(app.name);
      expect(text.removeFromHistory("Docs")).toContain("Docs");
      expect(text.removeVisit("Docs")).toContain("Docs");
      expect(text.close("ChatGPT")).toContain("ChatGPT");
      expect(text.editBookmark("Claude")).toContain("Claude");
    }
    expect(uiTextFor("zh-Hans").tabs.bookmarks).toBe("书签");
    expect(JSON.stringify(uiTextFor("zh-Hans").tabs)).not.toContain("网页版");
  });
});

describe("Token usage's resets", () => {
  // A release check read "清掉全部 Agent已删除对话的数字？":
  // a Latin word in Chinese or Japanese is set off by spaces, whichever Agent is named.
  it("sets a named Agent off by spaces in Chinese and Japanese", () => {
    const zh = uiTextFor("zh-Hans").usageStats;
    expect(zh.resetDeletedConfirm(zh.resetAll)).toBe("清掉全部 Agent 已删除对话的数字？");
    expect(zh.resetDeletedConfirm("Claude Code")).toBe("清掉 Claude Code 已删除对话的数字？");
    expect(zh.resetTitle(zh.resetAll)).toBe("重置全部 Agent");
    expect(zh.resetTitle("Grok Build")).toBe("重置 Grok Build");
    expect(zh.resetFromNowConfirm("Muse Code")).toMatch(/^Muse Code 从现在起重新计？/);
    const ja = uiTextFor("ja").usageStats;
    expect(ja.resetTitle(ja.resetAll)).toBe("すべての Agent をリセット");
    expect(ja.resetDeletedConfirm("Antigravity")).toMatch(/^Antigravity の削除した会話/);
  });
});
