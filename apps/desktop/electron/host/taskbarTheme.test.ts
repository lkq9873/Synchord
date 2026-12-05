import { expect, it } from "vitest";

import { taskbarIsLightIn, trayIconName } from "./taskbarTheme";

it("reads the taskbar's own mode from Windows' setting, dark when it cannot tell", () => {
  const said = (value: string) => `\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    SystemUsesLightTheme    REG_DWORD    ${value}\r\n`;
  expect(taskbarIsLightIn(said("0x1"))).toBe(true);
  expect(taskbarIsLightIn(said("0x0"))).toBe(false);
  expect(taskbarIsLightIn("ERROR: The system was unable to find the specified registry key or value.")).toBe(false);
  // A black glyph on a light taskbar, a white one on a dark taskbar.
  expect(trayIconName(true)).toBe("tray-on-light.ico");
  expect(trayIconName(false)).toBe("tray-on-dark.ico");
});
