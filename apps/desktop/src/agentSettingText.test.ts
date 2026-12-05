import { describe, expect, it } from "vitest";

import { AGENT_SETTING_TEXT, agentSettingText } from "./agentSettingText";

const sources = Object.values(import.meta.glob(["../../../crates/agentd/src/antigravity_server/settings.rs", "../../../crates/agentd/src/acp_session/grok_settings.rs"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>).join("\n");

describe("Antigravity's and Grok Build's setting words", () => {
  it("are translated from the words agentd serves, each in both languages", () => {
    expect(sources).toContain("useAiCredits");
    expect(sources).toContain("compat.claude.rules");
    const zh = Object.keys(AGENT_SETTING_TEXT["zh-Hans"]);
    expect(Object.keys(AGENT_SETTING_TEXT.ja).sort()).toEqual([...zh].sort());
    // Agentd writes the long ones over several lines; joined, each is its source's.
    const joined = sources.replace(/"\s*\\?\n\s*"/g, "").replace(/\\\n\s*/g, "");
    for (const english of zh) expect(joined, english).toContain(english);
  });

  // Grok Build's whole catalog is drawn on its settings page, so none of it stays in English.
  it("say every key Grok Build's settings page lists, and when its keys take effect, in both languages", () => {
    const grok = Object.values(import.meta.glob("../../../crates/agentd/src/acp_session/grok_settings.rs", { query: "?raw", import: "default", eager: true }) as Record<string, string>).join("\n");
    const described = [...grok.matchAll(/description: "((?:[^"\\]|\\.)*)",/g)].map((match) => match[1]);
    const fixed = [...grok.matchAll(/const (?:TAKES_EFFECT|NOTE): &str = "((?:[^"\\]|\\.)*)";/g)].map((match) => match[1]);
    expect(described.length).toBeGreaterThan(80);
    expect(fixed).toHaveLength(2);
    for (const english of [...described, ...fixed]) {
      for (const locale of ["zh-Hans", "ja"] as const) expect(agentSettingText(locale, english), `${locale}: ${english}`).not.toBe(english);
    }
  });

  it("show a changed sentence in its new English rather than a stale translation", () => {
    expect(agentSettingText("zh-Hans", "Allow access to files outside the workspace.")).toBe("允许访问工作区以外的文件。");
    expect(agentSettingText("zh-Hans", "Allow access to every file.")).toBe("Allow access to every file.");
    expect(agentSettingText("en", "Allow access to files outside the workspace.")).toBe("Allow access to files outside the workspace.");
  });
});
