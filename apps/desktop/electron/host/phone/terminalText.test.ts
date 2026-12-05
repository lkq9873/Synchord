import { describe, expect, it } from "vitest";
import { TerminalText } from "./terminalText";

// A sign-in terminal's screen for the phone (signIn.ts): what it shows last,
// as words, and every link it gave.
describe("a sign-in terminal's screen as words", () => {
  it("keeps the last frame of a screen that redraws itself, as Claude Code's login does", () => {
    const screen = new TerminalText();
    screen.write("\x1b[?25l\x1b[2K\x1b[1A\x1b[2K\x1b[G Opening browser to sign in…\r\n");
    screen.write("\x1b[2K\x1b[1A\x1b[2K\x1b[G Browser didn't open? Use the url below to sign in:\r\n\r\n");
    screen.write("\x1b[38;5;153mhttps://claude.ai/oauth/authorize?code=true&client_id=fixture&state=abc\x1b[39m\r\n\r\n Paste code here if prompted > ");
    expect(screen.text(10_000)).toBe(" Browser didn't open? Use the url below to sign in:\n\nhttps://claude.ai/oauth/authorize?code=true&client_id=fixture&state=abc\n\n Paste code here if prompted >");
    expect(screen.links()).toEqual(["https://claude.ai/oauth/authorize?code=true&client_id=fixture&state=abc"]);
  });

  it("overwrites after a carriage return, erases, backspaces, and keeps a hyperlink's target", () => {
    const screen = new TerminalText();
    screen.write("Waiting.\rWaiting..\rDone     \x1b[5D\x1b[K!\n");
    screen.write("ab\bc\n");
    screen.write("\x1b]8;;https://accounts.x.ai/device?code=WXYZ\x07Open the device page\x1b]8;;\x07\n");
    expect(screen.text(10_000)).toBe("Done!\nac\nOpen the device page");
    expect(screen.links()).toEqual(["https://accounts.x.ai/device?code=WXYZ"]);
  });

  it("waits for an escape split between two chunks, and keeps a link seen whole after a part of it", () => {
    const screen = new TerminalText();
    screen.write("Open https://auth.openai.com/codex/dev");
    screen.write("ice\x1b[");
    screen.write("0m now.\n");
    expect(screen.text(10_000)).toBe("Open https://auth.openai.com/codex/device now.");
    expect(screen.links()).toEqual(["https://auth.openai.com/codex/device"]);
  });

  // The screens captured in the phone's 1000 x 40 terminal on
  // 2026-11-13, byte for byte but for codes, ids and state.
  it("reads Grok Build's, Muse Code's and Claude Code's real sign-in screens: their lines, and each one link", () => {
    const grok = new TerminalText(40);
    grok.write("\r\nTo sign in, open this URL in your browser:\r\n\r\n  https://accounts.x.ai/oauth2/device?user_code=ABCD-EFGH\r\n\r\nConfirm this code in your browser:\r\n\r\n  ABCD-EFGH\r\n\r\n"
      + "\x1b[90mOnly continue with a code you requested. Don't share it with anyone.\x1b[0m\r\n\r\nWaiting for authorization...\r\n");
    expect(grok.text(16_384)).toBe("\nTo sign in, open this URL in your browser:\n\n  https://accounts.x.ai/oauth2/device?user_code=ABCD-EFGH\n\nConfirm this code in your browser:\n\n  ABCD-EFGH\n\n"
      + "Only continue with a code you requested. Don't share it with anyone.\n\nWaiting for authorization...");
    expect(grok.links()).toEqual(["https://accounts.x.ai/oauth2/device?user_code=ABCD-EFGH"]);

    const muse = new TerminalText(40);
    muse.write("Muse Code updated 1.4.8-R6256.1 -> 1.4.18-R8587.1\r\nOpen this page to sign in:\r\n  https://auth.meta.com/oauth/device/?code=ABCD-EFGH\r\nconfirm this code matches:\r\n  ABCD-EFGH\r\n\r\nPress Enter to open it in your browser:");
    expect(muse.text(16_384).split("\n").slice(-6)).toEqual(["Open this page to sign in:", "  https://auth.meta.com/oauth/device/?code=ABCD-EFGH", "confirm this code matches:", "  ABCD-EFGH", "", "Press Enter to open it in your browser:"]);
    expect(muse.links()).toEqual(["https://auth.meta.com/oauth/device/?code=ABCD-EFGH"]);

    // The link is a hyperlink's target and its coloured words both; the one
    // this computer's browser opens (a localhost redirect) is never printed.
    const link = "https://claude.com/cai/oauth/authorize?code=true&client_id=FIXTURE&response_type=code&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback"
      + "&scope=org%3Acreate_api_key+user%3Aprofile+user%3Ainference+user%3Asessions%3Aclaude_code+user%3Amcp_servers+user%3Afile_upload+user%3Aplugins&code_challenge=FIXTURE&code_challenge_method=S256&state=FIXTURE";
    const claude = new TerminalText(40);
    claude.write(`Opening browser to sign in…\r\nIf the browser didn't open, visit: \x1b]8;;${link}\x07\x1b[94m${link}\x1b[39m\x1b]8;;\x07\r\nPaste code here if prompted > \x1b[?25h`);
    expect(claude.text(16_384)).toBe(`Opening browser to sign in…\nIf the browser didn't open, visit: ${link}\nPaste code here if prompted >`);
    expect(claude.links()).toEqual([link]);
  });

  it("is bounded: the end of the words within the limit, and at most eight links", () => {
    const screen = new TerminalText();
    for (let index = 0; index < 400; index += 1) screen.write(`line ${index} https://example.invalid/${index}\n`);
    const text = screen.text(100);
    expect(text.length).toBe(100);
    expect(text.endsWith("line 399 https://example.invalid/399")).toBe(true);
    expect(screen.links()).toHaveLength(8);
  });
});
