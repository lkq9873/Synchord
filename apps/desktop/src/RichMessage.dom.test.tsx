// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LinkOpener } from "./linkOpener";
import { RichMessage } from "./RichMessage";

afterEach(cleanup);

function show(open?: (url: string) => boolean) {
  const message = <RichMessage onOpenReference={() => undefined} workspacePath="/projects/alpha">{"See [the docs](https://docs.example.com/guide)."}</RichMessage>;
  render(open ? <LinkOpener.Provider value={open}>{message}</LinkOpener.Provider> : message);
  return screen.getByRole("link", { name: "the docs" });
}

// Links in a conversation open in the built-in browser by default.
describe("a link in a conversation", () => {
  it("opens where the browser's setting says, and goes no further", () => {
    const open = vi.fn(() => true);
    const link = show(open);
    expect(fireEvent.click(link)).toBe(false);
    expect(open).toHaveBeenCalledWith("https://docs.example.com/guide");
  });

  it("leaves a click with a key held, or one the setting declines, to the person's own browser", () => {
    const open = vi.fn(() => false);
    const link = show(open);
    expect(fireEvent.click(link, { ctrlKey: true })).toBe(true);
    expect(fireEvent.click(link, { shiftKey: true })).toBe(true);
    expect(open).not.toHaveBeenCalled();
    expect(fireEvent.click(link)).toBe(true);
    expect(open).toHaveBeenCalledOnce();
    expect(link.getAttribute("target")).toBe("_blank");
  });

  it("is a plain link where nothing chooses for it", () => {
    expect(fireEvent.click(show())).toBe(true);
  });
});
