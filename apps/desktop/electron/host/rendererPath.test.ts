import { posix, win32 } from "node:path";
import { describe, expect, it } from "vitest";

import { rendererFile } from "./rendererPath";

describe("the workbench's own files", () => {
  const windowsRoot = "C:\\Program Files\\Synchord\\resources\\app\\dist";
  const posixRoot = "/opt/synchord/resources/app/dist";

  it("serves a file under the root, and the page at the root", () => {
    expect(rendererFile(windowsRoot, "/assets/index.js", win32)).toEqual({ file: `${windowsRoot}\\assets\\index.js` });
    expect(rendererFile(posixRoot, "/", posix)).toEqual({ file: `${posixRoot}/index.html` });
  });

  it("refuses another drive, a drive-relative path and a share on Windows", () => {
    // `relative` answers with the other drive's absolute path, which holds no `..`.
    for (const escape of ["/D:%5Caudit%5Coutside.txt", "/D:/audit/outside.txt", "/D:outside.txt", "/%5C%5Cserver%5Cshare%5Cfile.txt", "//server/share/file.txt"]) {
      expect(rendererFile(windowsRoot, escape, win32), escape).toEqual({ status: 403 });
    }
  });

  it("refuses a way up, however it is spelled", () => {
    for (const escape of ["/../secret", "/assets/../../secret", "/%2e%2e/secret", "/..%5C..%5Csecret", "/assets/%2e%2e%5C%2e%2e%5Csecret"]) {
      expect(rendererFile(windowsRoot, escape, win32), escape).toEqual({ status: 403 });
    }
    for (const escape of ["/../secret", "/%2e%2e/%2e%2e/etc/passwd", "/%2Fetc%2Fpasswd", "/a%00.html"]) {
      expect(rendererFile(posixRoot, escape, posix), escape).toEqual({ status: 403 });
    }
  });

  it("refuses a path that is not valid percent-encoding", () => {
    expect(rendererFile(posixRoot, "/%E0%A4%A", posix)).toEqual({ status: 400 });
  });
});
