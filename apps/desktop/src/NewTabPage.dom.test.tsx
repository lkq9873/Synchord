// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const host = vi.hoisted(() => ({ history: [] as { url: string; title: string; visitedAtMs: number }[], icons: {} as Record<string, string>, calls: [] as [string, unknown][] }));
vi.mock("./desktopHost", () => ({ invokeHost: vi.fn(async (command: string, payload: { url?: string }) => {
  host.calls.push([command, payload]);
  if (command === "webHistoryList") return host.history;
  if (command === "webFavicon") return host.icons[new URL(payload.url!).origin] ?? null;
  return undefined;
}) }));

import { NewTabPage } from "./NewTabPage";
import { WEB_APPS } from "./webAppCatalog";
import { readBookmarks, writeBookmarks } from "./webBookmarks";

beforeEach(() => {
  localStorage.clear();
  // The five web apps, as a person who uses them adds them.
  writeBookmarks(WEB_APPS.map((app) => ({ id: app.id, title: app.name, url: app.url })));
  host.history = [];
  host.icons = {};
  host.calls = [];
});
afterEach(cleanup);

function show() {
  const onOpen = vi.fn();
  const onAddress = vi.fn();
  const onClearData = vi.fn();
  render(<NewTabPage onAddress={onAddress} onClearData={onClearData} onOpen={onOpen} tools={[]} />);
  const bookmarks = () => screen.getByRole("heading", { name: "Bookmarks" }).closest("section")!.querySelector(".new-tab-bookmarks") as HTMLElement;
  return { onOpen, onAddress, onClearData, bookmarks };
}

const tileNames = (list: HTMLElement) => Array.from(list.querySelectorAll(".new-tab-bookmark > .new-tab-app strong")).map((name) => name.textContent);

describe("the new tab's bookmarks", () => {
  /**
   * "网页版" became bookmarks, the five web apps among
   * them and still opened as their own signed-in tabs.
   */
  it("opens a bookmark of a web app in the app's own tab", () => {
    const { onOpen, onAddress, bookmarks } = show();
    expect(screen.queryByText("Web apps")).toBeNull();
    expect(tileNames(bookmarks())).toEqual(["ChatGPT", "Claude", "Gemini", "Grok", "Meta AI"]);
    fireEvent.click(within(bookmarks()).getByRole("button", { name: /^Claude/ }));
    expect(onOpen).toHaveBeenCalledWith("web:claude");
    expect(onAddress).not.toHaveBeenCalled();
  });

  it("adds a bookmark with an address, a title and an icon, and opens it as a page", () => {
    const { onAddress, bookmarks } = show();
    fireEvent.click(screen.getByRole("button", { name: "Add a bookmark" }));
    const form = screen.getByRole("form", { name: "Add a bookmark" });
    fireEvent.change(within(form).getByLabelText("Address"), { target: { value: "docs.example.com/guide" } });
    fireEvent.change(within(form).getByLabelText("Title"), { target: { value: "Guide" } });
    fireEvent.change(within(form).getByLabelText("Icon"), { target: { value: "📘 notes" } });
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    expect(screen.queryByRole("form")).toBeNull();
    expect(tileNames(bookmarks()).at(-1)).toBe("Guide");
    const tile = within(bookmarks()).getByRole("button", { name: /^Guide/ });
    expect(tile.querySelector(".new-tab-app-mark")?.textContent).toBe("📘");
    fireEvent.click(tile);
    expect(onAddress).toHaveBeenCalledWith("https://docs.example.com/guide");
    // Kept on this computer, read back as written.
    expect(readBookmarks().at(-1)).toMatchObject({ title: "Guide", url: "https://docs.example.com/guide", mark: "📘" });
  });

  it("refuses what is no address, and says so", () => {
    show();
    fireEvent.click(screen.getByRole("button", { name: "Add a bookmark" }));
    const form = screen.getByRole("form", { name: "Add a bookmark" });
    fireEvent.change(within(form).getByLabelText("Address"), { target: { value: "how to cook rice" } });
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    expect(within(form).getByRole("alert").textContent).toMatch(/not an address/);
    expect(readBookmarks()).toHaveLength(5);
  });

  it("edits and deletes a bookmark, the web apps' own included", () => {
    const { onOpen, onAddress, bookmarks } = show();
    fireEvent.click(screen.getByRole("button", { name: "Edit ChatGPT" }));
    const form = screen.getByRole("form", { name: "Edit ChatGPT" });
    expect((within(form).getByLabelText("Address") as HTMLInputElement).value).toBe("https://chatgpt.com/");
    fireEvent.change(within(form).getByLabelText("Title"), { target: { value: "Work chat" } });
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    expect(tileNames(bookmarks())[0]).toBe("Work chat");
    // Still ChatGPT's own address: still its signed-in tab, its mark kept.
    fireEvent.click(within(bookmarks()).getByRole("button", { name: /^Work chat/ }));
    expect(onOpen).toHaveBeenCalledWith("web:chatgpt");

    // A deeper page of the site is a page.
    fireEvent.click(screen.getByRole("button", { name: "Edit Work chat" }));
    fireEvent.change(within(screen.getByRole("form")).getByLabelText("Address"), { target: { value: "https://chatgpt.com/gpts" } });
    fireEvent.click(within(screen.getByRole("form")).getByRole("button", { name: "Save" }));
    fireEvent.click(within(bookmarks()).getByRole("button", { name: /^Work chat/ }));
    expect(onAddress).toHaveBeenCalledWith("https://chatgpt.com/gpts");

    fireEvent.click(screen.getByRole("button", { name: "Edit Grok" }));
    fireEvent.click(within(screen.getByRole("form")).getByRole("button", { name: "Delete" }));
    expect(tileNames(bookmarks())).toEqual(["Work chat", "Claude", "Gemini", "Meta AI"]);
    cleanup();
    // Read again, as the next new tab does.
    expect(tileNames(show().bookmarks())).toEqual(["Work chat", "Claude", "Gemini", "Meta AI"]);
  });

  // Not everyone uses the five web apps.
  it("starts with no bookmarks, only the way to add one", () => {
    localStorage.clear();
    const { bookmarks } = show();
    expect(tileNames(bookmarks())).toEqual([]);
    expect(screen.getByRole("button", { name: "Add a bookmark" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Add back/ })).toBeNull();
  });

  // Other browsers show a site's logo where no picture was set.
  it("draws a bookmark's site icon where it has no picture or mark", async () => {
    host.icons["https://icons.example"] = "data:image/png;base64,AAAA";
    const { bookmarks } = show();
    fireEvent.click(screen.getByRole("button", { name: "Add a bookmark" }));
    const form = screen.getByRole("form", { name: "Add a bookmark" });
    fireEvent.change(within(form).getByLabelText("Address"), { target: { value: "icons.example" } });
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    const tile = within(bookmarks()).getByRole("button", { name: /^icons\.example/ });
    await waitFor(() => expect(tile.querySelector(".new-tab-app-mark.site img")?.getAttribute("src")).toBe("data:image/png;base64,AAAA"));
  });

  it("puts a page just visited one press from a bookmark of it", async () => {
    host.history = [{ url: "https://news.example.com/today", title: "Today's news", visitedAtMs: 1 }];
    const { bookmarks } = show();
    fireEvent.click(await screen.findByRole("button", { name: "Bookmark Today's news" }));
    const form = screen.getByRole("form", { name: "Add a bookmark" });
    expect((within(form).getByLabelText("Address") as HTMLInputElement).value).toBe("https://news.example.com/today");
    expect((within(form).getByLabelText("Title") as HTMLInputElement).value).toBe("Today's news");
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    expect(tileNames(bookmarks()).at(-1)).toBe("Today's news");
    // Kept, so not offered again.
    expect(screen.queryByRole("button", { name: "Bookmark Today's news" })).toBeNull();
  });

  // A recent page could not be removed.
  it("removes a recent page from the history", async () => {
    host.history = [
      { url: "https://news.example.com/today", title: "Today's news", visitedAtMs: 2 },
      { url: "https://docs.example.com/", title: "Docs", visitedAtMs: 1 },
    ];
    show();
    fireEvent.click(await screen.findByRole("button", { name: "Remove Today's news from the history" }));
    expect(screen.queryByText("Today's news")).toBeNull();
    expect(host.calls).toContainEqual(["webHistoryRemove", { url: "https://news.example.com/today" }]);
    expect(screen.getByText("Docs")).toBeTruthy();
  });

  // History and clearing were only in an open page's menu.
  it("opens the history and the downloads, and clears browsing data, from the new tab", () => {
    const { onOpen, onClearData } = show();
    fireEvent.click(screen.getByRole("button", { name: "History" }));
    expect(onOpen).toHaveBeenCalledWith("history");
    fireEvent.click(screen.getByRole("button", { name: "Downloads" }));
    expect(onOpen).toHaveBeenCalledWith("downloads");
    fireEvent.click(screen.getByRole("button", { name: "Clear browsing data…" }));
    expect(onClearData).toHaveBeenCalledOnce();
  });

  it("gives up an edit on Escape without keeping anything", () => {
    show();
    fireEvent.click(screen.getByRole("button", { name: "Edit Claude" }));
    const form = screen.getByRole("form", { name: "Edit Claude" });
    fireEvent.change(within(form).getByLabelText("Title"), { target: { value: "Changed" } });
    fireEvent.keyDown(within(form).getByLabelText("Title"), { key: "Escape" });
    expect(screen.queryByRole("form")).toBeNull();
    expect(readBookmarks()[1].title).toBe("Claude");
  });
});
