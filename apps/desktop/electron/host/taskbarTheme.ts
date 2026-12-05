import { execFile } from "node:child_process";

/**
 * The notification area's icon is the glyph alone, without a ground, as
 * Claude's and ChatGPT's desktop apps draw theirs:
 * white on a dark taskbar, black on a light one. Windows keeps the taskbar's
 * mode apart from the apps' (Settings > Personalization > Colors, "Choose your
 * default Windows mode"), and Electron's `nativeTheme` follows the apps', so
 * the taskbar's own setting is read. Unknown reads as dark, Windows 10's
 * default taskbar.
 */
export function taskbarIsLightIn(regQueryOutput: string): boolean {
  return /SystemUsesLightTheme\s+REG_DWORD\s+0x0*1\b/i.test(regQueryOutput);
}

export function taskbarIsLight(): Promise<boolean> {
  if (process.platform !== "win32") return Promise.resolve(false);
  return new Promise((resolve) => {
    execFile("reg", ["query", "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "/v", "SystemUsesLightTheme"],
      { windowsHide: true, timeout: 3000 }, (error, stdout) => resolve(!error && taskbarIsLightIn(String(stdout))));
  });
}

/** The tray icon's file for a taskbar of that mode, beside the other resources. */
export function trayIconName(light: boolean): string {
  return light ? "tray-on-light.ico" : "tray-on-dark.ico";
}
