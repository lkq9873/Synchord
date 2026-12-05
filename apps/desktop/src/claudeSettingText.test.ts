import { describe, expect, it } from "vitest";

import { CLAUDE_SETTING_TEXT, settingDescription } from "./claudeSettingText";

const sources = import.meta.glob(["../../../crates/agentd/src/claude_settings.rs", "../../../crates/agentd/src/claude_settings/*.rs"], {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

/**
 * Every description the catalog serves: the words with a space among the
 * string literals of `catalog()` and of the files beside it up to their
 * tests (a key, a kind or a choice has none), read literal by literal so a
 * choice list's `", "` is no description. A panic's message (`.expect("…")`,
 * as the settings probe's layer has) is served to no one.
 */
function served(): Set<string> {
  const found = new Set<string>();
  for (const [path, source] of Object.entries(sources)) {
    const start = path.endsWith("/claude_settings.rs") ? source.indexOf("pub(crate) fn catalog()") : 0;
    const body = path.endsWith("/claude_settings.rs") ? source.slice(start, source.indexOf("\n}\n", start)) : source.slice(0, source.indexOf("#[cfg(test)]"));
    for (const literal of body.matchAll(/"((?:[^"\\]|\\.)*)"/g)) {
      const at = literal.index ?? 0;
      if (body.slice(Math.max(0, at - 7), at) === "expect(") continue;
      if (literal[1].includes(" ")) found.add(literal[1].replaceAll('\\"', '"'));
    }
  }
  return found;
}

describe("Claude Code's setting descriptions", () => {
  it("are each translated, in both languages, from the words agentd serves", () => {
    const words = served();
    // The thirty-one keys of the catalog measured on 2.1.300, five more of 2.1.329's,
    // attribution's three fields, and Auto mode's and the sandbox's thirty-six (controls.rs).
    expect(words.size).toBe(75);
    expect(words).toContain("Paths the sandbox can read.");
    for (const table of Object.values(CLAUDE_SETTING_TEXT)) expect(Object.keys(table).sort()).toEqual([...words].sort());
  });

  it("show a changed description in its new English rather than a stale translation", () => {
    expect(settingDescription("zh-Hans", "Persisted effort level for supported models.")).toBe("支持的模型所用的推理强度，会保存下来。");
    expect(settingDescription("zh-Hans", "Persisted effort level for every model.")).toBe("Persisted effort level for every model.");
    expect(settingDescription("en", "Persisted effort level for supported models.")).toBe("Persisted effort level for supported models.");
  });
});
