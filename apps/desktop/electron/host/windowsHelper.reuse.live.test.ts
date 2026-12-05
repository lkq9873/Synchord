import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface, type Interface } from "node:readline";

import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { WindowsHelper } from "./windowsHelper";
import { WindowsTools } from "./windowsTools";

/**
 * A-019 with the real helper and handles Windows really reuses: a window's
 * handle handed out again, in the same process, must not carry the grant or
 * the approved operation of the window it named before; and a control moved
 * into another window must not be operated through a reference read in the
 * first.
 *
 * The probe's reused windows are never shown, and the two that hold a
 * control are shown off every screen, out of the taskbar and without taking
 * the focus: nothing appears to the person at the desk. They close with the
 * probe. Getting the same handle back takes some 32,766
 * windows created and destroyed (about 40 s). Set
 * `SYNCHORD_LIVE_WINDOWS_REUSE=1` on Windows to run it; elsewhere, and
 * without it, it is skipped rather than passing.
 */
const live = process.platform === "win32" && process.env.SYNCHORD_LIVE_WINDOWS_REUSE === "1";
const powershell = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
const script = resolve(import.meta.dirname, "../resources/windows-ui.ps1");

const PROBE = String.raw`
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class ReuseProbe {
  delegate IntPtr WndProc(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct WNDCLASS { public uint style; public WndProc proc; public int cls, wnd; public IntPtr instance, icon, cursor, brush; public string menu, name; }
  [StructLayout(LayoutKind.Sequential)] struct MSG { public IntPtr hwnd; public uint message; public IntPtr wParam, lParam; public uint time; public int x, y, lPrivate; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern ushort RegisterClass(ref WNDCLASS c);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateWindowEx(uint ex, string cls, string title, uint style, int x, int y, int w, int h, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);
  [DllImport("user32.dll")] static extern bool DestroyWindow(IntPtr hwnd);
  [DllImport("user32.dll")] static extern IntPtr SetParent(IntPtr child, IntPtr parent);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr DefWindowProc(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hwnd, int command);
  [DllImport("user32.dll")] static extern int GetMessage(out MSG m, IntPtr hwnd, uint min, uint max);
  [DllImport("user32.dll")] static extern bool TranslateMessage(ref MSG m);
  [DllImport("user32.dll")] static extern IntPtr DispatchMessage(ref MSG m);
  [DllImport("kernel32.dll")] static extern IntPtr GetModuleHandle(string name);
  const uint Recycle = 0x8001, Move = 0x8002, Quit = 0x8003;
  static WndProc keep = Proc;
  static IntPtr module, first, host, other, button;
  const string Class = "SynchordReuseProbe";
  static void Say(string line) { Console.Out.WriteLine(line); Console.Out.Flush(); }
  static IntPtr Make(string title) { return CreateWindowEx(0, Class, title, 0, 0, 0, 320, 160, IntPtr.Zero, IntPtr.Zero, module, IntPtr.Zero); }
  // UI Automation lists the controls of a window that is shown: these are,
  // off every screen, out of the taskbar, never taking the focus.
  static IntPtr Offscreen(string title, int top) {
    IntPtr window = CreateWindowEx(0x08000080, Class, title, 0x00C00000, -32000, top, 320, 160, IntPtr.Zero, IntPtr.Zero, module, IntPtr.Zero);
    ShowWindow(window, 4);
    return window;
  }
  static IntPtr Proc(IntPtr hwnd, uint msg, IntPtr w, IntPtr l) {
    if (msg == Recycle) {
      IntPtr gone = first;
      DestroyWindow(gone);
      for (int made = 1; made <= 200000; made++) {
        IntPtr next = Make("Synchord reuse probe");
        if (next == gone) { first = next; Say("reused " + next.ToInt64() + " " + made); return IntPtr.Zero; }
        DestroyWindow(next);
      }
      Say("none");
      return IntPtr.Zero;
    }
    if (msg == Move) { SetParent(button, other); Say("moved"); return IntPtr.Zero; }
    if (msg == Quit) { Environment.Exit(0); }
    return DefWindowProc(hwnd, msg, w, l);
  }
  public static void Run() {
    module = GetModuleHandle(null);
    var c = new WNDCLASS { proc = keep, instance = module, name = Class };
    RegisterClass(ref c);
    first = Make("Synchord reuse probe");
    host = Offscreen("Synchord reuse probe host", -32000);
    other = Offscreen("Synchord reuse probe other", -31700);
    // WS_CHILD | WS_VISIBLE inside a window that is never shown.
    button = CreateWindowEx(0, "BUTTON", "Probe button", 0x50000000, 10, 10, 120, 30, host, new IntPtr(1), module, IntPtr.Zero);
    Say("ready " + System.Diagnostics.Process.GetCurrentProcess().Id + " " + first.ToInt64() + " " + host.ToInt64() + " " + other.ToInt64());
    var reader = new Thread(() => {
      string line;
      while ((line = Console.In.ReadLine()) != null) {
        if (line == "recycle") PostMessage(host, Recycle, IntPtr.Zero, IntPtr.Zero);
        if (line == "move") PostMessage(host, Move, IntPtr.Zero, IntPtr.Zero);
      }
      PostMessage(host, Quit, IntPtr.Zero, IntPtr.Zero);
    });
    reader.IsBackground = true;
    reader.Start();
    MSG m;
    while (GetMessage(out m, IntPtr.Zero, 0, 0) > 0) { TranslateMessage(ref m); DispatchMessage(ref m); }
  }
}
"@
[ReuseProbe]::Run()
`;

interface Window { window: string; instance: string; title: string }
interface Control { ref: string; type: string; name?: string }

function nextLine(lines: Interface, prefix: string, ms: number): Promise<string> {
  return new Promise((resolved, rejected) => {
    const timer = setTimeout(() => { lines.off("line", listen); rejected(new Error(`no "${prefix}" line in ${ms} ms`)); }, ms);
    const listen = (line: string) => {
      if (!line.startsWith(prefix)) return;
      clearTimeout(timer);
      lines.off("line", listen);
      resolved(line);
    };
    lines.on("line", listen);
  });
}

describe.skipIf(!live)("the Windows helper with handles Windows reuses (A-019)", () => {
  let directory: string;
  let probe: ChildProcessWithoutNullStreams;
  let lines: Interface;
  let helper: WindowsHelper;
  let pid: string;
  let first: string, host: string, other: string;

  beforeAll(async () => {
    directory = mkdtempSync(join(tmpdir(), "synchord-windows-reuse-"));
    writeFileSync(join(directory, "probe.ps1"), PROBE);
    probe = spawn(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", join(directory, "probe.ps1")], { windowsHide: true });
    lines = createInterface({ input: probe.stdout });
    [, pid, first, host, other] = (await nextLine(lines, "ready ", 60_000)).split(" ");
    helper = new WindowsHelper(() => spawn(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script], { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] }));
  }, 90_000);

  afterAll(() => {
    helper?.stop();
    probe?.stdin.end();
    probe?.kill();
    rmSync(directory, { recursive: true, force: true });
  });

  it("refuses the window a reused handle names now: its grant and an operation approved for the one before", async () => {
    const tools = new WindowsTools(helper, () => []);
    const connection = new AbortController().signal;
    const context = (requestId: string) => ({ requestId, sessionId: "live-session", turnId: "live-turn" });
    const before = await helper.call("describe", { window: first, owner: "live-session", exclude: [] }) as { window: Window };
    // A conversation grant to act in it, and an inspection approved and not
    // yet run, both for the window as it is now.
    const grantBefore = await tools.request("windows.prepare", { context: context("press-before"), operation: { action: "press", window: first, keys: "x" } }, connection) as { grant?: { kind: string; scope: string } };
    expect(grantBefore.grant).toEqual({ kind: "act", scope: `${first}@${before.window.instance}` });
    tools.cancel(context("press-before"), connection);
    await tools.request("windows.prepare", { context: context("inspect-pending"), operation: { action: "inspect", window: first } }, connection);

    probe.stdin.write("recycle\n");
    const reused = await nextLine(lines, "reused ", 240_000);
    const [, handle, made] = reused.split(" ");
    // Windows gave the same handle to another window of the same process.
    expect(handle).toBe(first);
    expect(Number(made)).toBeGreaterThan(1);

    // The approved inspection does not run against the new window.
    await expect(tools.request("windows.execute", context("inspect-pending"), connection)).rejects.toThrow("That window has closed");
    const after = await helper.call("describe", { window: first, owner: "live-session", exclude: [] }) as { window: Window };
    await expect(helper.call("inspect", { window: first, instance: before.window.instance, owner: "live-session", exclude: [] })).rejects.toMatchObject({ code: "unknownWindow" });
    await expect(helper.call("screenshot", { window: first, instance: before.window.instance, exclude: [] })).rejects.toMatchObject({ code: "unknownWindow" });
    // A grant for the old window does not cover the new one: agentd matches
    // the scope exactly, and it differs.
    const grantAfter = await tools.request("windows.prepare", { context: context("press-after"), operation: { action: "press", window: first, keys: "x" } }, connection) as { grant?: { kind: string; scope: string } };
    tools.cancel(context("press-after"), connection);
    expect(grantAfter.grant?.scope).toBe(`${first}@${after.window.instance}`);
    expect(grantAfter.grant?.scope).not.toBe(grantBefore.grant?.scope);
    // Same process, same start: only the window's lifetime, as this run of
    // the helper counts it, tells them apart.
    expect(before.window.instance).toMatch(new RegExp(`^${pid}:\\d+:[0-9a-f]{8}\\.0$`));
    expect(after.window.instance.split(":").slice(0, 2)).toEqual(before.window.instance.split(":").slice(0, 2));
    expect(after.window.instance).toMatch(/\.1$/);
  }, 300_000);

  it("refuses a reference to a control the app moved into another window", async () => {
    const owner = "live-moved";
    const inspected = await helper.call("inspect", { window: host, owner, exclude: [] }) as { elements: Control[] };
    const button = inspected.elements.find((element) => element.name === "Probe button");
    expect(button, JSON.stringify(inspected)).toBeDefined();
    const still = await helper.call("describe", { reference: button!.ref, owner, exclude: [] }) as { window: Window; element: Control };
    expect(still.window.window).toBe(host);
    expect(still.element.name).toBe("Probe button");
    probe.stdin.write("move\n");
    await nextLine(lines, "moved", 30_000);
    await expect(helper.call("describe", { reference: button!.ref, owner, exclude: [] })).rejects.toMatchObject({ code: "staleReference", message: expect.stringContaining("no longer in that window") });
    await expect(helper.call("click", { reference: button!.ref, owner, exclude: [] })).rejects.toMatchObject({ code: "staleReference" });
    // Read again, it is found where it is now.
    const moved = await helper.call("inspect", { window: other, owner, exclude: [] }) as { elements: Control[] };
    expect(moved.elements.some((element) => element.name === "Probe button")).toBe(true);
  }, 120_000);
});
