import { describe, expect, it, vi } from "vitest";

import { startWslInstall, wslInstallCommand } from "./wslInstall";

describe("starting Windows' installer for WSL", () => {
  it("asks for the administrator to turn WSL on, and keeps the window that says to restart", () => {
    const { program, args } = wslInstallCommand("wsl");
    expect(program).toBe("powershell.exe");
    expect(args.at(-1)).toBe("Start-Process -FilePath cmd.exe -ArgumentList '/c','wsl.exe --install & pause' -Verb RunAs");
  });

  it("adds a distribution without that question, in a window where its first run can ask", () => {
    const { args } = wslInstallCommand("distribution");
    expect(args.at(-1)).toBe("Start-Process -FilePath wsl.exe -ArgumentList '--install','-d','Ubuntu'");
    expect(args.at(-1)).not.toContain("RunAs");
  });

  it("only starts it, and says so", async () => {
    const run = vi.fn().mockResolvedValue({ code: 0, output: "" });
    expect(await startWslInstall("wsl", "win32", run)).toEqual({ started: true });
    expect(run).toHaveBeenCalledWith("powershell.exe", wslInstallCommand("wsl").args);
  });

  it("reports an installer that did not start, with what Windows said", async () => {
    // The administrator question answered No.
    const refused = vi.fn().mockResolvedValue({ code: 1, output: "Start-Process : This command cannot be run due to the error: The operation was canceled by the user.\r\n" });
    expect(await startWslInstall("wsl", "win32", refused)).toEqual({ started: false, detail: "Start-Process : This command cannot be run due to the error: The operation was canceled by the user." });
    const absent = vi.fn().mockResolvedValue({ code: null, output: "", spawnError: "spawn powershell.exe ENOENT" });
    expect(await startWslInstall("distribution", "win32", absent)).toEqual({ started: false, detail: "spawn powershell.exe ENOENT" });
  });

  it("takes nothing else to run, and nothing off Windows", async () => {
    const run = vi.fn();
    await expect(startWslInstall("wsl.exe --unregister Ubuntu", "win32", run)).rejects.toThrow("installWsl takes wsl or distribution");
    await expect(startWslInstall("wsl", "linux", run)).rejects.toThrow("Windows only");
    expect(run).not.toHaveBeenCalled();
  });
});
