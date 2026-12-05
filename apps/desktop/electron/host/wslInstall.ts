/**
 * Windows' own installer for WSL, started for a computer that has none (a new computer was told to "install WSL" and left there).
 *
 * `wsl.exe --install` turns the Windows features on, which Windows asks the
 * administrator for, and installs Ubuntu, its default distribution; the
 * computer then needs a restart. With WSL already there and no distribution,
 * `wsl.exe --install -d Ubuntu` adds one without that question. Either runs
 * in a console window of its own, where its progress and its questions (a
 * Linux user name and password) are the installer's to show.
 *
 * Synchord only starts it: it does not wait, restart the computer or answer
 * for the person. Not run by any check here; on a computer without WSL this
 * is unverified.
 */
import { spawn } from "node:child_process";

export type WslInstallKind = "wsl" | "distribution";

export interface WslInstallStart {
  started: boolean;
  /** What PowerShell said when it did not start: a refused administrator question among them. */
  detail?: string;
}

/**
 * The feature install keeps its window after it ends (`pause`): what it says
 * last is that the computer must restart. A distribution's install goes on to
 * its own first-run questions in the same window.
 */
export function wslInstallCommand(kind: WslInstallKind): { program: string; args: string[] } {
  const start = kind === "wsl"
    ? "Start-Process -FilePath cmd.exe -ArgumentList '/c','wsl.exe --install & pause' -Verb RunAs"
    : "Start-Process -FilePath wsl.exe -ArgumentList '--install','-d','Ubuntu'";
  return { program: "powershell.exe", args: ["-NoProfile", "-NonInteractive", "-Command", start] };
}

type Run = (program: string, args: string[]) => Promise<{ code: number | null; output: string; spawnError?: string }>;

const runHidden: Run = (program, args) => new Promise((resolve) => {
  const chunks: Buffer[] = [];
  const child = spawn(program, args, { stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
  const timer = setTimeout(() => child.kill(), 120_000);
  child.stdout?.on("data", (chunk: Buffer) => chunks.push(chunk));
  child.stderr?.on("data", (chunk: Buffer) => chunks.push(chunk));
  child.on("error", (error) => { clearTimeout(timer); resolve({ code: null, output: "", spawnError: error.message }); });
  child.on("close", (code) => { clearTimeout(timer); resolve({ code, output: Buffer.concat(chunks).toString("utf8") }); });
});

export async function startWslInstall(kind: unknown, platform: NodeJS.Platform = process.platform, run: Run = runHidden): Promise<WslInstallStart> {
  if (kind !== "wsl" && kind !== "distribution") throw new Error("installWsl takes wsl or distribution");
  if (platform !== "win32") throw new Error("WSL is installed on Windows only");
  const command = wslInstallCommand(kind);
  const result = await run(command.program, command.args);
  if (result.spawnError) return { started: false, detail: result.spawnError.slice(0, 512) };
  // Start-Process returns once the window is open; a refused administrator
  // question, or no wsl.exe to start, is its error.
  if (result.code !== 0) return { started: false, detail: result.output.trim().slice(0, 512) || undefined };
  return { started: true };
}
