import { describe, expect, it } from "vitest";

import { MAX_BOOKMARKS, bookmarkApp, bookmarkInitial, bookmarkMark, bookmarkUrl, readBookmarks, writeBookmarks } from "./webBookmarks";

class MemoryStorage {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
}

describe("the new tab's bookmarks", () => {
  /**
   * Not everyone uses the vendors' five web apps, which
   * every desktop showed until it kept a list of its own -- every desktop
   * starts with none, one used before too.
   */
  it("starts every desktop with none", () => {
    expect(readBookmarks(new MemoryStorage())).toEqual([]);
    const used = new MemoryStorage();
    used.setItem("synchord.desktop.settings.v11", "{}");
    expect(readBookmarks(used)).toEqual([]);
  });

  it("keeps what the person made of them, an empty list included", () => {
    const storage = new MemoryStorage();
    expect(writeBookmarks([], storage)).toBe(true);
    expect(readBookmarks(storage)).toEqual([]);
    const own = [{ id: "b1", title: "Docs", url: "https://docs.example.com/guide", mark: "📘" }, { id: "claude", title: "Claude", url: "https://claude.ai/" }];
    expect(writeBookmarks(own, storage)).toBe(true);
    expect(readBookmarks(storage)).toEqual(own);
  });

  it("drops an entry it cannot trust, not the list", () => {
    const storage = new MemoryStorage();
    storage.setItem("synchord.desktop.bookmarks.v1", JSON.stringify({ schemaVersion: 1, bookmarks: [
      { id: "b1", title: "Fine", url: "https://example.com/" },
      { id: "b2", title: "Script", url: "javascript:alert(1)" },
      { id: "b3", title: "Pass", url: "https://me:secret@example.com/" },
      { id: "b4", title: "Picture", url: "https://example.com/", picture: "https://tracker.example/pixel.png" },
      { id: "b1", title: "Again", url: "https://example.org/" },
      { id: "b5", title: "Extra", url: "https://example.org/", onclick: "x" },
    ] }));
    expect(readBookmarks(storage).map((bookmark) => bookmark.id)).toEqual(["b1"]);
    storage.setItem("synchord.desktop.bookmarks.v1", "not json");
    expect(readBookmarks(storage)).toEqual([]);
    // Nothing it would not read back is written.
    expect(writeBookmarks([{ id: "b9", title: "Bad", url: "ftp://example.com/" }], storage)).toBe(false);
    expect(writeBookmarks(Array.from({ length: MAX_BOOKMARKS + 1 }, (_, index) => ({ id: `b${index}`, title: "", url: "https://example.com/" })), storage)).toBe(false);
  });

  it("reads an address as the address bar does, but never as a search", () => {
    expect(bookmarkUrl("example.com")).toBe("https://example.com/");
    expect(bookmarkUrl(" https://example.com/a?b=1 ")).toBe("https://example.com/a?b=1");
    expect(bookmarkUrl("localhost:5173")).toBe("http://localhost:5173/");
    expect(bookmarkUrl("192.168.1.20:8080/admin")).toBe("http://192.168.1.20:8080/admin");
    for (const bad of ["", "how to cook rice", "javascript:alert(1)", "mailto:a@example.com", "file:///etc/passwd", "https://me:pw@example.com"]) {
      expect(bookmarkUrl(bad), bad).toBeUndefined();
    }
  });

  /**
   * A vendor's app opens only at its own start, which is where its tab goes;
   * a deeper page of its site, or its site over http, opens as a page.
   */
  it("opens a vendor's app for its own address alone", () => {
    expect(bookmarkApp("https://chatgpt.com/")).toBe("chatgpt");
    expect(bookmarkApp("https://www.chatgpt.com/")).toBe("chatgpt");
    expect(bookmarkApp("https://meta.ai/")).toBe("meta");
    expect(bookmarkApp("https://www.meta.ai/")).toBe("meta");
    expect(bookmarkApp("https://claude.ai/new")).toBeUndefined();
    expect(bookmarkApp("https://chatgpt.com/?q=hi")).toBeUndefined();
    expect(bookmarkApp("http://claude.ai/")).toBeUndefined();
    expect(bookmarkApp("https://example.com/")).toBeUndefined();
  });

  it("keeps a mark of a letter or two, or one emoji however it is made", () => {
    expect(bookmarkMark("  Docs ")).toBe("Do");
    expect(bookmarkMark("文档")).toBe("文档");
    expect(bookmarkMark("👩‍💻 code")).toBe("👩‍💻");
    expect(bookmarkMark("🇯🇵")).toBe("🇯🇵");
    expect(bookmarkMark("   ")).toBeUndefined();
    expect(bookmarkMark("a\u0007")).toBeUndefined();
    expect(bookmarkInitial({ title: "docs", url: "https://example.com/" })).toBe("D");
    expect(bookmarkInitial({ title: "", url: "https://www.example.com/" })).toBe("E");
  });
});
