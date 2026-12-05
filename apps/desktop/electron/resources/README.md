# Packaged host resources

Everything in this directory is copied next to the application, outside the
program files, and is readable at `process.resourcesPath` in the packaged host.

- `agentd-linux` — the matching Linux service. Absent from a checkout on
  purpose: it is a build output, not source, and a stale one is worse than
  none because Settings would offer to install it. Put the release `agentd`
  here (or point `SYNCHORD_EMBEDDED_AGENTD` at it) before packaging.
- `windows-ui.ps1` — the Windows tool's helper: Windows PowerShell with UI
  Automation, started by `electron/host/windowsHelper.ts` when a conversation
  first reads or operates another app's window. Keep it ASCII (Windows
  PowerShell reads a script without a byte order mark in the system's code
  page).
- `icon.ico` (Windows packages only) is not kept here: electron-builder copies
  `electron/build/icon.ico` beside these files, and the notification area's
  icon is read from it, at the size Windows asks for.
- `synchord-preview.json` — optional preview identity, `{ "id", "name",
  "userDataDir", "titleSuffix" }`. It decides the state directory, so a preview
  that carries one cannot read or write the installed application's data.
