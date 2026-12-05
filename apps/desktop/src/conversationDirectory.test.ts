import { describe, expect, it } from "vitest";

import { typedDirectory } from "./conversationDirectory";

describe("the folder /cd was given, as the conversation's side writes it", () => {
  it("passes a folder of the conversation's own side, or one relative to its folder, as typed", () => {
    expect(typedDirectory("  sub/dir ", "wsl")).toEqual({ kind: "as-is", path: "sub/dir" });
    expect(typedDirectory("/home/me/app", "wsl")).toEqual({ kind: "as-is", path: "/home/me/app" });
    expect(typedDirectory("C:\\work\\app", "windows")).toEqual({ kind: "as-is", path: "C:\\work\\app" });
    expect(typedDirectory("..\\other", "windows")).toEqual({ kind: "as-is", path: "..\\other" });
    // With one service, nothing to tell apart.
    expect(typedDirectory("/srv/app", undefined)).toEqual({ kind: "as-is", path: "/srv/app" });
  });

  it("takes a quoted folder with spaces in its name, and nothing for nothing", () => {
    expect(typedDirectory("\"My Project\"", "wsl")).toEqual({ kind: "as-is", path: "My Project" });
    expect(typedDirectory("'C:\\My Work'", "windows")).toEqual({ kind: "as-is", path: "C:\\My Work" });
    expect(typedDirectory("   ", "wsl")).toBeUndefined();
    expect(typedDirectory("\"\"", "wsl")).toBeUndefined();
  });

  it("hands a Windows folder given to a WSL conversation to the host to name it as WSL does", () => {
    expect(typedDirectory("C:\\Users\\me\\app", "wsl")).toEqual({ kind: "windows", path: "C:\\Users\\me\\app" });
    expect(typedDirectory("\\\\wsl.localhost\\Ubuntu\\home\\me", "wsl")).toEqual({ kind: "windows", path: "\\\\wsl.localhost\\Ubuntu\\home\\me" });
  });

  it("names a WSL mount of a drive as that drive for a Windows conversation", () => {
    expect(typedDirectory("/mnt/d/src/app", "windows")).toEqual({ kind: "as-is", path: "D:\\src\\app" });
    expect(typedDirectory("/mnt/c", "windows")).toEqual({ kind: "as-is", path: "C:\\" });
  });

  // The Windows service reads `/work/app` as `\work\app` on
  // its own drive, and a bare `C:` as its process's folder on that drive.
  it("refuses what would land on another folder of the same name on Windows", () => {
    expect(typedDirectory("/home/me/app", "windows")).toEqual({ kind: "refused", reason: "linuxOnWindows" });
    expect(typedDirectory("/work/app", "windows")).toEqual({ kind: "refused", reason: "linuxOnWindows" });
    expect(typedDirectory("C:", "windows")).toEqual({ kind: "refused", reason: "driveRelative" });
    expect(typedDirectory("D:src", "windows")).toEqual({ kind: "refused", reason: "driveRelative" });
  });
});
