import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

import { afterAll, beforeAll, describe, expect, it } from "vitest";

import { WindowsHelper } from "./windowsHelper";

/**
 * The real helper (`resources/windows-ui.ps1`) against a real window.
 *
 * The window is Synchord's own probe: a Windows Forms form placed far off
 * every screen and out of the taskbar, so nothing appears to the person at
 * the desk, and it closes itself. Set `SYNCHORD_LIVE_WINDOWS_UI=1` on Windows
 * to run this; elsewhere, and without it, it is skipped rather than passing.
 */
const live = process.platform === "win32" && process.env.SYNCHORD_LIVE_WINDOWS_UI === "1";
const powershell = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
const script = resolve(import.meta.dirname, "../resources/windows-ui.ps1");

const PROBE = `
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object System.Windows.Forms.Form
$form.Text = "Synchord live probe"
$form.ShowInTaskbar = $false
$form.StartPosition = [System.Windows.Forms.FormStartPosition]::Manual
$form.Location = New-Object System.Drawing.Point(-32000, -32000)
$form.Size = New-Object System.Drawing.Size(360, 240)
$note = New-Object System.Windows.Forms.TextBox
$note.AccessibleName = "Note"; $note.Location = New-Object System.Drawing.Point(10, 10); $note.Width = 300
$secret = New-Object System.Windows.Forms.TextBox
$secret.AccessibleName = "Secret"; $secret.UseSystemPasswordChar = $true; $secret.Text = "hunter2"; $secret.Location = New-Object System.Drawing.Point(10, 40); $secret.Width = 300
$echo = New-Object System.Windows.Forms.Button
$echo.Text = "Echo"; $echo.Location = New-Object System.Drawing.Point(10, 70)
$result = New-Object System.Windows.Forms.Label
$result.AccessibleName = "Result"; $result.Text = "(nothing)"; $result.Location = New-Object System.Drawing.Point(10, 110); $result.Width = 300
$echo.Add_Click({ $result.Text = "Echo: " + $note.Text; $result.AccessibleName = $result.Text })
$form.Controls.AddRange(@($note, $secret, $echo, $result))
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 60000
$timer.Add_Tick({ $form.Close() })
$timer.Start()
[Console]::Out.WriteLine("pid " + $PID)
[System.Windows.Forms.Application]::Run($form)
`;

interface Control { ref: string; type: string; name?: string; value?: string; states?: string[]; actions?: string[] }
interface Inspection { window: { window: string; title: string }; elements: Control[] }

describe.skipIf(!live)("the Windows helper with a real window", () => {
  let directory: string;
  let probe: ChildProcessWithoutNullStreams;
  let probePid: number;
  let helper: WindowsHelper;

  beforeAll(async () => {
    directory = mkdtempSync(join(tmpdir(), "synchord-windows-ui-"));
    writeFileSync(join(directory, "probe.ps1"), PROBE);
    probe = spawn(powershell, ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", join(directory, "probe.ps1")], { windowsHide: true });
    const lines = createInterface({ input: probe.stdout });
    probePid = await new Promise<number>((resolved) => lines.once("line", (line) => resolved(Number(line.split(" ")[1]))));
    helper = new WindowsHelper(() => spawn(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script], { windowsHide: true, stdio: ["pipe", "pipe", "pipe"] }));
  }, 60_000);

  afterAll(() => {
    helper?.stop();
    probe?.kill();
    rmSync(directory, { recursive: true, force: true });
  });

  it("finds, reads, fills in, presses and captures the window, and leaves out what it must", async () => {
    let id: string | undefined;
    for (let attempt = 0; attempt < 20 && !id; attempt += 1) {
      const listed = await helper.call("list", { exclude: [] }) as { windows: Array<{ window: string; title: string }> };
      id = listed.windows.find((window) => window.title === "Synchord live probe")?.window;
      if (!id) await new Promise((wait) => setTimeout(wait, 250));
    }
    expect(id).toBeDefined();
    const owner = "live-session";
    const inspected = await helper.call("inspect", { window: id, owner, exclude: [] }) as Inspection;
    const find = (name: string) => inspected.elements.find((element) => element.name === name)!;
    expect(find("Note")).toMatchObject({ type: "Edit", actions: ["type"] });
    // A password field is named, never read or offered for typing.
    expect(find("Secret")).toMatchObject({ type: "Edit", states: ["password"] });
    expect(find("Secret").value).toBeUndefined();
    expect(JSON.stringify(inspected)).not.toContain("hunter2");
    await expect(helper.call("type", { reference: find("Secret").ref, text: "x", owner, exclude: [] })).rejects.toMatchObject({ code: "password" });

    const typed = await helper.call("type", { reference: find("Note").ref, text: "hello 你好", owner, exclude: [] }) as { element: Control };
    expect(typed.element.value).toBe("hello 你好");
    await helper.call("click", { reference: find("Echo").ref, owner, exclude: [] });
    const after = await helper.call("inspect", { window: id, owner, exclude: [] }) as Inspection;
    expect(after.elements.some((element) => element.name === "Echo: hello 你好")).toBe(true);
    // The first inspection's references died with the second.
    await expect(helper.call("click", { reference: find("Echo").ref, owner, exclude: [] })).rejects.toMatchObject({ code: "staleReference" });
    // Another conversation cannot use this one's references.
    const echo = after.elements.find((element) => element.name === "Echo")!;
    await expect(helper.call("click", { reference: echo.ref, owner: "another-session", exclude: [] })).rejects.toMatchObject({ code: "staleReference" });

    // Keys, as window messages: a key the app turns into a character lands
    // before what follows it, and characters arrive as they are.
    const note = after.elements.find((element) => element.name === "Note")!;
    const pressed = await helper.call("press", { reference: note.ref, keys: "{End}ab{Backspace}c 好{Enter}", owner, exclude: [] }) as { element: Control };
    expect(pressed.element.value).toBe("hello 你好ac 好");
    await expect(helper.call("press", { reference: after.elements.find((element) => element.name === "Secret")!.ref, keys: "x", owner, exclude: [] })).rejects.toMatchObject({ code: "password" });
    await expect(helper.call("describe", { window: id, keys: "{Ctrl+Nope}", owner, exclude: [] })).rejects.toMatchObject({ code: "invalidKeys" });

    // A-019: the window names its instance -- its process, when that
    // started, and which of its handle's windows this is -- and an operation
    // prepared for another instance is refused.
    const described = await helper.call("describe", { window: id, keys: "x", owner, exclude: [] }) as { window: { instance: string }; focus?: Control };
    expect(described.window.instance).toMatch(new RegExp(`^${probePid}:\\d+:[0-9a-f]{8}\\.0$`));
    await expect(helper.call("screenshot", { window: id, instance: `${probePid}:1`, exclude: [] })).rejects.toMatchObject({ code: "unknownWindow" });
    await expect(helper.call("press", { window: id, instance: `${probePid + 1}:${described.window.instance.split(":")[1]}`, keys: "x", owner, exclude: [] })).rejects.toMatchObject({ code: "unknownWindow" });

    const shot = await helper.call("screenshot", { window: id, instance: described.window.instance, exclude: [] }) as { width: number; height: number; dataUrl: string };
    expect(shot.dataUrl.startsWith("data:image/png;base64,")).toBe(true);
    expect(shot.width).toBeGreaterThan(100);

    // A window of a process Synchord names as its own is never touched.
    await expect(helper.call("inspect", { window: id, owner, exclude: [probePid] })).rejects.toMatchObject({ code: "ownWindow" });
    const hidden = await helper.call("list", { exclude: [probePid] }) as { windows: Array<{ window: string }> };
    expect(hidden.windows.some((window) => window.window === id)).toBe(false);
  }, 120_000);
});
