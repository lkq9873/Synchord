import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { appendFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { WindowsHelper, WindowsFailure } from "./windowsHelper";

/**
 * Keys and a password field that has no window of its own: WPF draws
 * every control inside one window, so the window's own handle says nothing of
 * which control has the focus.
 *
 * Unlike the other live test, this one takes the desktop's focus: it brings
 * its own two windows forward in turn, so that one holds a focused password
 * field while it is active and while it is not. Run it only while nobody is
 * using the computer, with `SYNCHORD_LIVE_WINDOWS_FOCUS=1` on Windows. The
 * windows are Synchord's own probes, placed off every screen, and close
 * themselves.
 */
const live = process.platform === "win32" && process.env.SYNCHORD_LIVE_WINDOWS_FOCUS === "1";
const powershell = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
const script = resolve(import.meta.dirname, "../resources/windows-ui.ps1");

const PROBE = String.raw`
param([string]$Commands, [string]$Prefix = "")
Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class ProbeWin32 {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
  public static string Foreground() { var text = new StringBuilder(256); GetWindowText(GetForegroundWindow(), text, 256); return text.ToString(); }
  public static bool Bring(IntPtr hwnd) {
    if (SetForegroundWindow(hwnd) && GetForegroundWindow() == hwnd) return true;
    // Windows lets a process take the foreground after a key press: Alt,
    // pressed and released, is the usual way.
    keybd_event(0x12, 0, 0, UIntPtr.Zero); keybd_event(0x12, 0, 2, UIntPtr.Zero);
    SetForegroundWindow(hwnd);
    return GetForegroundWindow() == hwnd;
  }
}
"@
function Say([string]$line) { [Console]::Out.WriteLine($line); [Console]::Out.Flush() }
function Probe([string]$name, [double]$top, [bool]$withSecret) {
  $window = New-Object System.Windows.Window
  $window.Title = "Synchord focus probe " + $Prefix + $name
  $window.Width = 320; $window.Height = 160
  $window.WindowStartupLocation = [System.Windows.WindowStartupLocation]::Manual
  $window.Left = -32000; $window.Top = $top
  $window.ShowInTaskbar = $false
  $panel = New-Object System.Windows.Controls.StackPanel
  $note = New-Object System.Windows.Controls.TextBox
  [System.Windows.Automation.AutomationProperties]::SetName($note, "Note")
  # A closure cannot see this script's functions: it writes for itself.
  $note.Add_TextChanged({ [Console]::Out.WriteLine("note " + $name + " " + $note.Text); [Console]::Out.Flush() }.GetNewClosure())
  $panel.Children.Add($note) | Out-Null
  $secret = $null
  if ($withSecret) {
    $secret = New-Object System.Windows.Controls.PasswordBox
    [System.Windows.Automation.AutomationProperties]::SetName($secret, "Secret")
    $secret.Add_PasswordChanged({ [Console]::Out.WriteLine("secret " + $name + " " + $secret.SecurePassword.Length); [Console]::Out.Flush() }.GetNewClosure())
    $panel.Children.Add($secret) | Out-Null
  }
  $window.Content = $panel
  return @{ Window = $window; Note = $note; Secret = $secret }
}
$probes = @{ A = (Probe "A" -32000 $true); B = (Probe "B" -31700 $false) }
$probes.A.Window.Show(); $probes.B.Window.Show()
$handled = 0
$poll = New-Object System.Windows.Threading.DispatcherTimer
$poll.Interval = [TimeSpan]::FromMilliseconds(100)
$poll.Add_Tick({
  $lines = @(Get-Content -LiteralPath $Commands -ErrorAction SilentlyContinue)
  while ($script:handled -lt $lines.Count) {
    $parts = $lines[$script:handled].Split(" ")
    $script:handled++
    $probe = $probes[$parts[1]]
    if ($parts[0] -eq "activate") {
      $hwnd = (New-Object System.Windows.Interop.WindowInteropHelper($probe.Window)).Handle
      $brought = [ProbeWin32]::Bring($hwnd)
      Say ("activated " + $parts[1] + " " + $brought + " foreground=" + [ProbeWin32]::Foreground())
    } elseif ($parts[0] -eq "focus") {
      $control = if ($parts[2] -eq "secret") { $probe.Secret } else { $probe.Note }
      $taken = $control.Focus()
      $focused = [System.Windows.Input.Keyboard]::FocusedElement
      Say ("focused " + $parts[1] + " " + $parts[2] + " " + $taken + " keyboard=" + $(if ($focused) { $focused.GetType().Name } else { "none" }))
    }
  }
})
$poll.Start()
$exit = New-Object System.Windows.Threading.DispatcherTimer
$exit.Interval = [TimeSpan]::FromSeconds(150)
$exit.Add_Tick({ [System.Windows.Threading.Dispatcher]::CurrentDispatcher.InvokeShutdown() })
$exit.Start()
Say ("ready " + $PID)
[System.Windows.Threading.Dispatcher]::Run()
`;

describe.skipIf(!live)("keys and a password field without a window of its own", () => {
  let directory: string;
  let commands: string;
  let probe: ChildProcessWithoutNullStreams;
  // Another app, to be in front while the first is wholly in the background.
  let other: ChildProcessWithoutNullStreams;
  let otherCommands: string;
  const said: string[] = [];
  let helper: WindowsHelper;

  /** The first line from `from` on that matches. */
  async function until(match: (line: string) => boolean, what: string, from = 0): Promise<string> {
    for (let wait = 0; wait < 100; wait += 1) {
      const line = said.slice(from).find(match);
      if (line) return line;
      await new Promise((settle) => setTimeout(settle, 100));
    }
    throw new Error(`the probe did not say ${what}; it said ${JSON.stringify(said)}`);
  }

  async function command(line: string, reply: string, file = commands): Promise<string> {
    const before = said.length;
    appendFileSync(file, `${line}\n`);
    return await until((heard) => heard.startsWith(reply), reply, before);
  }

  async function press(window: string, keys: string): Promise<{ done?: string; to?: string; code?: string; message?: string }> {
    try {
      return await helper.call("press", { window, keys, owner: "focus-probe", exclude: [] }) as { done: string; to: string };
    } catch (error) {
      return { code: (error as WindowsFailure).code, message: (error as Error).message };
    }
  }

  beforeAll(async () => {
    directory = mkdtempSync(join(tmpdir(), "synchord-windows-focus-"));
    commands = join(directory, "commands.txt");
    writeFileSync(commands, "");
    writeFileSync(join(directory, "probe.ps1"), PROBE);
    probe = spawn(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", join(directory, "probe.ps1"), commands], { windowsHide: true });
    createInterface({ input: probe.stdout }).on("line", (line) => said.push(line));
    createInterface({ input: probe.stderr }).on("line", (line) => said.push(`stderr ${line}`));
    await until((line) => line.startsWith("ready "), "ready");
    otherCommands = join(directory, "other.txt");
    writeFileSync(otherCommands, "");
    const before = said.length;
    other = spawn(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", join(directory, "probe.ps1"), otherCommands, "X"], { windowsHide: true });
    createInterface({ input: other.stdout }).on("line", (line) => said.push(`other ${line}`));
    await until((line) => line.startsWith("other ready "), "the other app ready", before);
    helper = new WindowsHelper(() => spawn(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script], { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] }));
  }, 60_000);

  afterAll(() => {
    helper?.stop();
    probe?.kill();
    other?.kill();
    rmSync(directory, { recursive: true, force: true });
  });

  it("never sends keys into a focused password field, active or not", async () => {
    const listed = await helper.call("list", { exclude: [] }) as { windows: Array<{ window: string; title: string }> };
    const id = (name: string) => listed.windows.find((window) => window.title === `Synchord focus probe ${name}`)!.window;
    const [a, b] = [id("A"), id("B")];
    const observed: Record<string, unknown> = {};

    // A in front, its password field focused.
    observed.activeA = await command("activate A", "activated A");
    observed.focusSecret = await command("focus A secret", "focused A secret");
    observed.describeActive = await helper.call("describe", { window: a, keys: "x", owner: "focus-probe", exclude: [] }).catch((error: Error) => error.message);
    observed.pressActive = await press(a, "abc");

    // B in front: A is inactive, and its focus stays on the password field.
    observed.activeB = await command("activate B", "activated B");
    observed.describeInactive = await helper.call("describe", { window: a, keys: "x", owner: "focus-probe", exclude: [] }).catch((error: Error) => error.message);
    observed.pressInactive = await press(a, "def");

    // A window without a password field still takes keys, inactive or not.
    observed.focusNoteB = await command("focus B note", "focused B note");
    observed.pressPlainActive = await press(b, "hi");
    observed.activeAAgain = await command("activate A", "activated A");
    observed.pressPlainInactive = await press(b, "yo");

    // The whole app in the background, another app in front, and the app's
    // last focus on the password field.
    observed.activeAForBackground = await command("activate A", "activated A");
    observed.focusSecretAgain = await command("focus A secret", "focused A secret");
    observed.otherInFront = await command("activate A", "other activated A", otherCommands);
    observed.pressBackground = await press(a, "ghi");
    await new Promise((settle) => setTimeout(settle, 800));
    // Back in front, with the focus back on the field: nothing was held for it.
    observed.backInFront = await command("activate A", "activated A");
    await new Promise((settle) => setTimeout(settle, 800));
    observed.said = said;
    console.log(JSON.stringify(observed, null, 1));

    // Whatever the window's state, the password field received nothing.
    expect(said.filter((line) => line.startsWith("secret ") && !line.endsWith(" 0"))).toEqual([]);
    // Active: UI Automation names the focused password field.
    expect(observed.pressActive).toMatchObject({ code: "password" });
    // Inactive: the app's focus is in its other window, where WPF would hand
    // the keys (measured: they typed into this password field before).
    expect(observed.pressInactive).toMatchObject({ code: "focusElsewhere" });
    expect(observed.pressPlainInactive).toMatchObject({ code: "focusElsewhere" });
    // A window whose own control has the focus still takes keys.
    expect(observed.pressPlainActive).toMatchObject({ done: "pressed" });
    expect(said).toContain("note B hi");
    // Wholly in the background, an app's last focus is not where posted keys
    // go: WPF has no keyboard focus then, and they are dropped (measured).
    expect(observed.pressBackground).toMatchObject({ done: "pressed" });
  }, 120_000);
});
