import { describe, expect, it } from "vitest";

import { addressToUrl, pageName } from "./webAddress";

describe("what the address bar opens", () => {
  it("opens an address as it is", () => {
    expect(addressToUrl("https://example.com/a?b=1")).toBe("https://example.com/a?b=1");
    expect(addressToUrl("  http://example.com  ")).toBe("http://example.com/");
  });

  it("gives a bare host https, and this computer's servers http", () => {
    expect(addressToUrl("example.com")).toBe("https://example.com/");
    expect(addressToUrl("docs.example.co.jp/path#part")).toBe("https://docs.example.co.jp/path#part");
    expect(addressToUrl("localhost:5173")).toBe("http://localhost:5173/");
    expect(addressToUrl("127.0.0.1:8080/api")).toBe("http://127.0.0.1:8080/api");
    expect(addressToUrl("192.168.1.20")).toBe("http://192.168.1.20/");
  });

  it("searches for anything that is not an address", () => {
    expect(addressToUrl("electron webcontentsview")).toBe("https://www.google.com/search?q=electron%20webcontentsview");
    expect(addressToUrl("如何 使用 codex")).toBe("https://www.google.com/search?q=%E5%A6%82%E4%BD%95%20%E4%BD%BF%E7%94%A8%20codex");
    expect(addressToUrl("synchord")).toBe("https://www.google.com/search?q=synchord");
  });

  it("refuses what is not the web", () => {
    expect(addressToUrl("")).toBeUndefined();
    expect(addressToUrl("file:///etc/passwd")).toBeUndefined();
    expect(addressToUrl("javascript:alert(1)")).toBeUndefined();
    expect(addressToUrl("https://user:secret@example.com/")).toBeUndefined();
  });

  it("names a page by its title, else its host", () => {
    expect(pageName("https://example.com/a", "Example Domain")).toBe("Example Domain");
    expect(pageName("https://example.com/a", "  ")).toBe("example.com");
    expect(pageName("not a url")).toBe("not a url");
  });
});
