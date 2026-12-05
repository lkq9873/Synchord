import { describe, expect, it } from "vitest";

import { findMath, maskMath } from "./mathSource";

const formulas = (source: string) => findMath(source).map((span) => [span.tex, span.display]);

// The formulas in an answer are drawn as formulas.
describe("the formulas in an answer's Markdown", () => {
  it.each([
    ["$E=mc^2$", "E=mc^2", false],
    ["质能方程 $E=mc^2$ 成立", "E=mc^2", false],
    ["变量$x$的值", "x", false],
    ["\\(a_b + c_d\\)", "a_b + c_d", false],
    ["$a*b*c$", "a*b*c", false],
    ["$\\text{价格}=5$", "\\text{价格}=5", false],
    ["$$\\frac{a}{b}$$", "\\frac{a}{b}", true],
    ["$$ \\frac{a}{b} $$", "\\frac{a}{b}", true],
    ["$$\n\\frac{a}{b}\n$$", "\\frac{a}{b}", true],
    ["- $$ x $$", "x", true],
    ["\\[ x \\]", "x", true],
    ["\\[\n\\sum_{i=1}^n x_i\n\\]", "\\sum_{i=1}^n x_i", true],
    ["\\[a \\\\ b\\]", "a \\\\ b", true],
  ])("finds %s", (source, tex, display) => {
    expect(formulas(source)).toEqual([[tex, display]]);
  });

  it("finds several, in order", () => {
    expect(formulas("$x$, $y$ and \\(z\\)").map(([tex]) => tex)).toEqual(["x", "y", "z"]);
  });

  it.each([
    "It costs $5 each, or $6 with tax.",
    "From $5-$10 a month",
    "US$5 and US$6",
    "$5/month and [a link](https://example.com/$x)",
    "$5/month at https://example.com/a$",
    "Set $HOME/$USER first",
    "Run $(pwd)/$(ls) here",
    "Use ${A}/${B} here",
    "The shell's id is $$ and its parent's is $$ too",
    "\\$5 and \\$6",
    "Replace with $1 and $2, or $1/$2",
    "花了$5，还剩$",
    "$a and $b",
    "$a+$b",
    "$.ajax() then $.get()",
    "$foo bar$",
  ])("leaves %s as it is", (source) => {
    expect(findMath(source)).toEqual([]);
  });

  it.each([
    "```sh\necho $x$\n```",
    "~~~\n$x$\n~~~",
    "```\n$x$",
    "> ```\n> $x$\n> ```",
    "`$x$` and ``$y$``",
    "Before\n\n    $x$ indented\n",
  ])("does not look inside the code of %j", (source) => {
    expect(findMath(source)).toEqual([]);
  });

  it("finds a formula after code, and in an indented list item", () => {
    expect(formulas("```\n$a$\n```\n\n$b$").map(([tex]) => tex)).toEqual(["b"]);
    expect(formulas("- item\n\n    $x$ in the item").map(([tex]) => tex)).toEqual(["x"]);
  });

  it("does not run across a blank line, or stay open while an answer is still streaming", () => {
    expect(findMath("$$\na\n\nb\n$$")).toEqual([]);
    expect(findMath("\\[\na\n\n\\]")).toEqual([]);
    expect(findMath("Partly written $$\\frac{a}")).toEqual([]);
    expect(findMath("Partly written \\(a_b")).toEqual([]);
  });

  it("masks each formula with as many characters as it was written in", () => {
    const source = "**Before** $x^2$ between \\(y_1\\)\n\n$$\nz\n$$\nafter";
    const { markdown } = maskMath(source);
    expect(markdown).toHaveLength(source.length);
    expect(markdown.indexOf("between")).toBe(source.indexOf("between"));
    expect(markdown.indexOf("after")).toBe(source.indexOf("after"));
    expect(markdown).not.toContain("$");
  });

  it("names more formulas than one digit of the mask can hold", () => {
    const source = Array.from({ length: 40 }, (_, index) => `$x_{${index}}$`).join(" ");
    const tree = { type: "root", children: [{ type: "text", value: "" }] };
    const { markdown, plugin } = maskMath(source);
    tree.children[0]!.value = markdown;
    plugin?.()(tree);
    const drawn = tree.children.filter((node) => node.type !== "text") as unknown as { data: { hProperties: { tex: string } } }[];
    expect(drawn.map((node) => node.data.hProperties.tex)).toEqual(Array.from({ length: 40 }, (_, index) => `x_{${index}}`));
  });

  it("leaves a source alone that already holds the mask's characters", () => {
    const source = "$x$ \uFDD0";
    expect(maskMath(source)).toEqual({ markdown: source });
  });
});
