import { describe, expect, it } from "vitest";

import { hostPathOfAgentPath, isClaudeInsightsReport } from "./agentReport";

describe("hostPathOfAgentPath", () => {
  it("opens a WSL service's file on its Windows drive or through the distro's share", () => {
    expect(hostPathOfAgentPath("win32", "/mnt/d/work/.claude/usage-data/report.html", "Ubuntu")).toBe("D:\\work\\.claude\\usage-data\\report.html");
    expect(hostPathOfAgentPath("win32", "/home/person/.claude/usage-data/report.html", "Ubuntu")).toBe("\\\\wsl.localhost\\Ubuntu\\home\\person\\.claude\\usage-data\\report.html");
  });

  it("keeps a Windows service's own path, and a Linux desktop's", () => {
    expect(hostPathOfAgentPath("win32", "C:\\Users\\me\\.claude\\usage-data\\report.html", undefined)).toBe("C:\\Users\\me\\.claude\\usage-data\\report.html");
    expect(hostPathOfAgentPath("linux", "/home/me/.claude/usage-data/report.html", undefined)).toBe("/home/me/.claude/usage-data/report.html");
  });

  it("names nothing it cannot place", () => {
    expect(hostPathOfAgentPath("win32", "/home/person/report.html", undefined)).toBeUndefined();
    expect(hostPathOfAgentPath("win32", "usage-data/report.html", "Ubuntu")).toBeUndefined();
    expect(hostPathOfAgentPath("win32", "/home/person/report.html", "Ubuntu\\..")).toBeUndefined();
    expect(hostPathOfAgentPath("linux", "C:\\report.html", undefined)).toBeUndefined();
  });
});

describe("isClaudeInsightsReport", () => {
  it("takes Claude Code's report alone", () => {
    expect(isClaudeInsightsReport("/home/person/.claude/usage-data/report.html")).toBe(true);
    expect(isClaudeInsightsReport("C:\\Users\\me\\.claude\\usage-data\\report.html")).toBe(true);
    expect(isClaudeInsightsReport("/home/person/.claude/usage-data/report-2026-11-23.html")).toBe(false);
    expect(isClaudeInsightsReport("/home/person/.ssh/id_rsa")).toBe(false);
    expect(isClaudeInsightsReport("/home/person/.claude/../usage-data/report.html")).toBe(false);
  });
});
