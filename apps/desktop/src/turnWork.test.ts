import { describe, expect, it } from "vitest";

import { thoughtCaption, thoughtHeading, thoughtLines, thoughtText } from "./turnWork";

// A run's caption is the Agent's own first words, plain: no Markdown marks,
// nothing summarised, and no longer than a row could show a part of.
describe("a thought's caption", () => {
  it.each([
    ["**Checking the fixtures**\n\nThe resume answer has no turns.", "Checking the fixtures"],
    ["\n\n## Plan\nfirst", "Plan"],
    ["- look at `will_wake` in task_snapshot", "look at will_wake in task_snapshot"],
    ["正在定位 `will_wake` 字段在 serde 结构体中的定义位置。\n\n下一步", "正在定位 will_wake 字段在 serde 结构体中的定义位置。"],
    ["*Thinking it through*", "Thinking it through"],
    ["  \n***\n", undefined],
  ])("reads %j as %j", (text, caption) => {
    expect(thoughtCaption(text)).toBe(caption);
  });

  it("stops a long first line where a row could no longer show it", () => {
    const caption = thoughtCaption("word ".repeat(100))!;
    expect(caption.length).toBeLessThanOrEqual(200);
    expect(caption.endsWith("…")).toBe(true);
  });
});

// The phone shows the thinking a run began with as a few plain lines above it.
describe("a thought's lines", () => {
  it("keeps each line with words, without Markdown's marks", () => {
    expect(thoughtLines("**Investigating the hung check**\n\ntask-193 was `canceled`.\n- then the script")).toBe("Investigating the hung check\ntask-193 was canceled.\nthen the script");
  });
});

// Codex begins each summary with a heading of its own; the phone's thought
// line says it.
describe("a thought's heading", () => {
  it("is a first line of bold words alone or a Markdown heading, and nothing else", () => {
    expect(thoughtHeading("\n**Checking the build**\n\nThe script runs first.")).toBe("Checking the build");
    expect(thoughtHeading("## Plan\nthen")).toBe("Plan");
    expect(thoughtHeading("The **build** runs first.")).toBeUndefined();
    expect(thoughtHeading("")).toBeUndefined();
  });
});

// A thought as it reads opened (E): Codex's summaries that are
// headings alone are plain lines; any other thought keeps its own Markdown.
describe("a thought's words", () => {
  it("reads Codex's headings alone as plain lines, one a paragraph", () => {
    expect(thoughtText(["**Checking the build**\n\n**Reading the log**", "\n\n**Fixing it**\n\n"])).toBe("Checking the build\n\nReading the log\n\nFixing it");
    expect(thoughtText(["__Planning__"])).toBe("Planning");
  });

  it("keeps a heading with words after it, and plain prose, as written", () => {
    expect(thoughtText(["**Checking the build**\n\nThe script runs **first**."])).toBe("**Checking the build**\n\nThe script runs **first**.");
    expect(thoughtText(["The push path validates.", "  ", "Then the tests."])).toBe("The push path validates.\n\nThen the tests.");
    expect(thoughtText(["The **build** runs first."])).toBe("The **build** runs first.");
    expect(thoughtText(["", "  "])).toBe("");
  });
});
