// @vitest-environment jsdom
import { cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { RichMessage } from "./RichMessage";

afterEach(cleanup);

function show(text: string) {
  return render(<RichMessage onOpenReference={() => undefined} sourcePositions workspacePath="/projects/alpha">{text}</RichMessage>).container;
}

const drawn = (container: HTMLElement, count: number) => waitFor(() => expect(container.querySelectorAll(".katex")).toHaveLength(count));

// Markdown took a formula's backslashes and read its stars as emphasis.
describe("a formula in an answer", () => {
  it("is drawn in each way an Agent writes one", async () => {
    const container = show("质能 $E=mc^2$，下标 \\(a_b\\)，星号 $a*b*c$\n\n$$\\frac{a}{b}$$\n\n\\[\nx \\\\ y\n\\]");
    await drawn(container, 5);
    expect(container.querySelectorAll(".katex-display")).toHaveLength(2);
    expect([...container.querySelectorAll("annotation")].map((node) => node.textContent)).toEqual(["E=mc^2", "a_b", "a*b*c", "\\frac{a}{b}", "x \\\\ y"]);
    expect(container.querySelector("em")).toBeNull();
  });

  it("leaves every block where it is in the source", async () => {
    const source = "First $x^2$ words.\n\n$$\ny\n$$\n\nThe last paragraph.";
    const container = show(source);
    await drawn(container, 2);
    const last = [...container.querySelectorAll<HTMLElement>("p")].at(-1)!;
    expect(last.textContent).toBe("The last paragraph.");
    expect(Number(last.dataset.srcStart)).toBe(source.indexOf("The last paragraph."));
    expect(Number(last.dataset.srcEnd)).toBe(source.length);
  });

  it("does not take money or code for a formula", async () => {
    const container = show("It costs $5 each, or $6 with tax. Run `echo $x$`.\n\n```sh\necho $y$\n```\n\n$z$");
    await drawn(container, 1);
    expect(container.textContent).toContain("It costs $5 each, or $6 with tax.");
    expect(container.querySelector("p code")?.textContent).toBe("echo $x$");
    expect(container.querySelector("pre")?.textContent).toContain("echo $y$");
  });

  it("keeps a table's cells whole, and a picture's words as they were written", async () => {
    const container = show("| a | b |\n| --- | --- |\n| $x|y$ | 2 |\n\n![$z$ plot](https://example.com/plot.png)");
    await drawn(container, 1);
    expect(container.querySelectorAll("tbody td")).toHaveLength(2);
    expect(container.querySelector(".remote-image-link")?.textContent).toContain("$z$ plot");
  });

  it("shows what KaTeX cannot read as it was written, and lets no formula make a link", async () => {
    const container = show("$\\frac{a$ and $\\href{javascript:alert(1)}{x}$");
    await waitFor(() => expect(container.querySelector(".katex-error")?.textContent).toContain("\\frac{a"));
    await drawn(container, 1);
    expect(container.querySelector("a")).toBeNull();
  });

  it("draws the formula once the answer has finished writing it", async () => {
    const view = render(<RichMessage onOpenReference={() => undefined} workspacePath="/projects/alpha">{"Part of $$\\frac{a}"}</RichMessage>);
    expect(view.container.querySelector(".katex")).toBeNull();
    view.rerender(<RichMessage onOpenReference={() => undefined} workspacePath="/projects/alpha">{"Part of $$\\frac{a}{b}$$"}</RichMessage>);
    await drawn(view.container, 1);
  });
});
