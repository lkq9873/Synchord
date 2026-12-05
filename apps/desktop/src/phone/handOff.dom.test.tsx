// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "../locale";
import { watchKeyboard } from "./keyboard";
import { guardLinks } from "./links";
import { PairingScreen, carryInManifest, handOffReload, pastedPairingCode, takePairingCode } from "./PairingScreen";
import { phoneLocale } from "./phoneLocale";

const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1";
const paired = () => new Response(JSON.stringify({ device: { id: "d1", name: "iPhone" }, token: "secret", serverId: "srv", protocolVersion: 1 }), { status: 201 });

/** The phone the page runs on: its browser, whether opened from the Home Screen, its clipboard. */
function phone(options: { agent?: string; homeScreen?: boolean; clipboard?: string } = {}) {
  Object.defineProperty(navigator, "userAgent", { configurable: true, value: options.agent ?? IPHONE });
  Object.defineProperty(navigator, "standalone", { configurable: true, value: options.homeScreen ?? false });
  const writeText = vi.fn(async () => undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { readText: async () => options.clipboard ?? "", writeText } });
  return { writeText };
}

beforeEach(() => {
  document.head.innerHTML = '<link rel="manifest" href="/phone/manifest.webmanifest">';
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  for (const name of ["userAgent", "standalone", "clipboard"]) Reflect.deleteProperty(navigator, name);
  history.replaceState(null, "", "/");
});

const manifest = () => document.querySelector('link[rel="manifest"]')!.getAttribute("href");

describe("the code in the address", () => {
  it("has an iPhone's Safari reload with it in the query, where the computer puts it in the manifest link", () => {
    phone();
    history.replaceState(null, "", "/phone/#pair=abcd-efgh-jkmn");
    const go = vi.fn();
    expect(handOffReload(go)).toBe(true);
    expect(go).toHaveBeenCalledWith("/phone/?pair=ABCDEFGHJKMN");
    // Not from the Home Screen app, another phone's browser, or without a whole code.
    phone({ homeScreen: true });
    expect(handOffReload(go)).toBe(false);
    phone({ agent: "Mozilla/5.0 (Linux; Android 15; Pixel 9)" });
    expect(handOffReload(go)).toBe(false);
    phone();
    history.replaceState(null, "", "/phone/#pair=ABCD");
    expect(handOffReload(go)).toBe(false);
    expect(go).toHaveBeenCalledTimes(1);
  });

  it("stays in an iPhone's Safari address for the Home Screen app, and leaves every other at once", () => {
    phone();
    history.replaceState(null, "", "/phone/?pair=ABCDEFGHJKMN");
    expect(takePairingCode()).toBe("ABCD-EFGH-JKMN");
    expect(location.search).toBe("?pair=ABCDEFGHJKMN");
    phone({ homeScreen: true });
    expect(takePairingCode()).toBe("ABCD-EFGH-JKMN");
    expect(location.pathname + location.search + location.hash).toBe("/phone/");
    history.replaceState(null, "", "/phone/#pair=ABCDEFGHJKMN");
    expect(takePairingCode()).toBe("ABCD-EFGH-JKMN");
    expect(location.hash).toBe("");
  });
});

describe("an iPhone's Safari opened from the QR link", () => {
  it("keeps the code for the Home Screen app, whose start page carries it, and pairs nothing itself", async () => {
    const { writeText } = phone();
    const fetchMock = vi.fn(async () => paired());
    vi.stubGlobal("fetch", fetchMock);
    render(<LocaleProvider locale="en"><PairingScreen carried="ABCD-EFGH-JKMN" onPaired={vi.fn()} /></LocaleProvider>);
    expect(screen.getByRole("heading", { name: "Add Synchord to your Home Screen" })).toBeTruthy();
    expect(manifest()).toBe("/phone/manifest.webmanifest?pair=ABCDEFGHJKMN");
    expect(fetchMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(writeText).toHaveBeenCalledWith("ABCDEFGHJKMN");

    // Or Safari after all: the code is filled in, the address and the manifest are plain again.
    history.replaceState(null, "", "/phone/?pair=ABCDEFGHJKMN");
    fireEvent.click(screen.getByRole("button", { name: "Use Synchord in Safari instead" }));
    expect(manifest()).toBe("/phone/manifest.webmanifest");
    expect(location.search).toBe("");
    expect(screen.getByDisplayValue("ABCD-EFGH-JKMN")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Connect" }));
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1));
  });

  it("is not asked of another phone's browser, which pairs with the code as before", () => {
    phone({ agent: "Mozilla/5.0 (Linux; Android 15; Pixel 9)" });
    render(<LocaleProvider locale="en"><PairingScreen carried="ABCD-EFGH-JKMN" onPaired={vi.fn()} /></LocaleProvider>);
    expect(screen.getByDisplayValue("ABCD-EFGH-JKMN")).toBeTruthy();
    expect(manifest()).toBe("/phone/manifest.webmanifest");
  });
});

describe("the Home Screen app", () => {
  it("pairs at once with the code its icon was added with", async () => {
    phone({ homeScreen: true });
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) => paired());
    vi.stubGlobal("fetch", fetchMock);
    const onPaired = vi.fn(async () => undefined);
    render(<LocaleProvider locale="en"><PairingScreen carried="ABCD-EFGH-JKMN" onPaired={onPaired} /></LocaleProvider>);
    await waitFor(() => expect(onPaired).toHaveBeenCalledWith({ token: "secret", deviceId: "d1", name: "iPhone", serverId: "srv" }));
    expect(JSON.parse(String(fetchMock.mock.calls[0][1]?.body))).toMatchObject({ code: "ABCDEFGHJKMN", name: "iPhone" });
  });

  it("asks for a new code when its icon's is spent, and takes one pasted", async () => {
    phone({ homeScreen: true, clipboard: "https://pc.tail1234.ts.net/phone/#pair=K7QM-2X9T-R4WD" });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "invalid_pairing_code", message: "x" } }), { status: 401 })));
    render(<LocaleProvider locale="zh-Hans"><PairingScreen carried="ABCD-EFGH-JKMN" onPaired={vi.fn()} /></LocaleProvider>);
    expect((await screen.findByRole("alert")).textContent).toContain("添加这个图标时带的配对码已经用过或过期了");
    expect(screen.getByText(/主屏幕上的这个应用和 Safari 分开保存配对/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "粘贴配对码" }));
    expect(await screen.findByDisplayValue("K7QM-2X9T-R4WD")).toBeTruthy();
  });

  it("reads a code or a pairing link from what was pasted", () => {
    expect(pastedPairingCode(" k7qm2x9tr4wd ")).toBe("K7QM-2X9T-R4WD");
    expect(pastedPairingCode("https://pc.tail1234.ts.net/phone/#pair=K7QM2X9TR4WD")).toBe("K7QM-2X9T-R4WD");
    expect(pastedPairingCode("hello")).toBeUndefined();
  });

  it("points the manifest back when the page leaves the steps", () => {
    const undo = carryInManifest("abcd-efgh-jkmn");
    expect(manifest()).toBe("/phone/manifest.webmanifest?pair=ABCDEFGHJKMN");
    undo();
    expect(manifest()).toBe("/phone/manifest.webmanifest");
  });
});

describe("the phone's language", () => {
  it("is the one chosen here, else the phone's own", () => {
    expect(phoneLocale(["ja-JP"])).toBe("ja");
    expect(phoneLocale(["ja-JP"], "zh-Hans")).toBe("zh-Hans");
    expect(phoneLocale(["zh-CN"], "en")).toBe("en");
    expect(phoneLocale(["fr-FR", "zh-TW"], "auto")).toBe("zh-Hans");
  });

  it("can be chosen before pairing", () => {
    phone({ agent: "Mozilla/5.0 (Linux; Android 15; Pixel 9)" });
    const onLanguage = vi.fn();
    render(<LocaleProvider locale="ja"><PairingScreen language="auto" onLanguage={onLanguage} onPaired={vi.fn()} /></LocaleProvider>);
    const picker = screen.getByRole("combobox", { name: "言語" });
    expect((picker as HTMLSelectElement).value).toBe("auto");
    fireEvent.change(picker, { target: { value: "zh-Hans" } });
    expect(onLanguage).toHaveBeenCalledWith("zh-Hans");
    expect(screen.getByRole("option", { name: "简体中文" })).toBeTruthy();
  });
});

describe("the keyboard", () => {
  it("lifts the composer by what it covers of the page, and gives it back", () => {
    const listeners = new Map<string, () => void>();
    const viewport = { height: 844, offsetTop: 0, addEventListener: (type: string, listener: () => void) => listeners.set(type, listener), removeEventListener: (type: string) => listeners.delete(type) };
    const view = { innerHeight: 844, scrollY: 0, visualViewport: viewport, document, requestAnimationFrame: (run: () => void) => { run(); return 0; }, scrollTo: vi.fn() } as unknown as Window;
    const root = document.createElement("div");
    const stop = watchKeyboard(root, view);
    expect(root.style.getPropertyValue("--phone-keyboard")).toBe("");
    // Up: 336 of the page is under it; iOS scrolled 20 into view itself.
    viewport.height = 488;
    viewport.offsetTop = 20;
    listeners.get("resize")!();
    expect(root.style.getPropertyValue("--phone-keyboard")).toBe("336px");
    expect(root.classList.contains("phone-keyboard-open")).toBe(true);
    viewport.height = 844;
    viewport.offsetTop = 0;
    listeners.get("resize")!();
    expect(root.style.getPropertyValue("--phone-keyboard")).toBe("0px");
    expect(root.classList.contains("phone-keyboard-open")).toBe(false);
    stop();
    expect(listeners.size).toBe(0);
  });
});

describe("links on the phone", () => {
  it("stay on this page or leave for the web, never for another address on the computer", () => {
    history.replaceState(null, "", "/phone/");
    const stop = guardLinks();
    document.body.innerHTML = [
      '<a id="file" href="/home/you/notes/run.py">run.py</a>',
      '<a id="relative" href="docs/PHONE.md">PHONE.md</a>',
      '<a id="api" href="/phone/api/v1/bootstrap">api</a>',
      '<a id="script" href="javascript:void(0)">script</a>',
      '<a id="session" href="#session=s1">session</a>',
      '<a id="web" href="https://example.invalid/docs" target="_blank">web</a>',
      '<a id="inside" href="/home/you/notes/run.py"><span id="word">run.py</span></a>',
    ].join("");
    const clicked = (id: string) => !document.getElementById(id)!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    expect(["file", "relative", "api", "script", "word"].map(clicked)).toEqual([true, true, true, true, true]);
    expect(clicked("web")).toBe(false);
    expect(clicked("session")).toBe(false);
    stop();
    // Nothing else is held back once it is gone.
    expect(clicked("file")).toBe(false);
    document.body.innerHTML = "";
  });
});

