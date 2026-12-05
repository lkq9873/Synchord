import { describe, expect, it } from "vitest";

import { parseConnectFailure } from "../../src/wslHost";
import {
  classifyExit,
  classifyPresence,
  classifyWslText,
  connectFailure,
  decodeWslOutput,
  embeddedAgentdFor,
  encodeConnectFailure,
  normalizeDistro,
  parseAgentdVersion,
  parseWslList,
  validAgentdPath,
  validDistroName,
} from "./wslText";

function utf16le(text: string, bom: boolean): Buffer {
  const body = Buffer.from(text, "utf16le");
  return bom ? Buffer.concat([Buffer.from([0xff, 0xfe]), body]) : body;
}

/**
 * `wsl.exe` is the awkward part of the Windows host, and it was awkward before
 * this migration for reasons that have nothing to do with the framework: the
 * output encoding varies by build, `--utf8` is not honoured everywhere, and the
 * headers are in the user's display language.
 */
describe("decoding wsl.exe output", () => {
  it("reads UTF-16 with and without a byte-order mark", () => {
    expect(decodeWslOutput(utf16le("Ubuntu", true))).toBe("Ubuntu");
    expect(decodeWslOutput(utf16le("Ubuntu", false))).toBe("Ubuntu");
  });

  it("reads big-endian UTF-16", () => {
    const body = Buffer.from("Ubuntu", "utf16le").swap16();
    expect(decodeWslOutput(Buffer.concat([Buffer.from([0xfe, 0xff]), body]))).toBe("Ubuntu");
  });

  it("reads plain UTF-8, and drops the NULs a mixed stream leaves behind", () => {
    expect(decodeWslOutput(Buffer.from("Ubuntu\n"))).toBe("Ubuntu\n");
    expect(decodeWslOutput(Buffer.from("Ub\0untu"))).toBe("Ubuntu");
  });

  it("answers an empty stream with an empty string", () => {
    expect(decodeWslOutput(new Uint8Array())).toBe("");
  });
});

describe("parsing the distribution list", () => {
  it("reads the default marker, state and version", () => {
    const list = parseWslList("  NAME            STATE           VERSION\n* Ubuntu          Running         2\n  Debian          Stopped         2\n");
    expect(list).toEqual([
      { name: "Ubuntu", state: "running", version: 2, default: true },
      { name: "Debian", state: "stopped", version: 2, default: false },
    ]);
  });

  it("reads the older (Default) suffix form", () => {
    expect(parseWslList("Ubuntu (Default)\n")).toEqual([
      { name: "Ubuntu", state: "unknown", version: 0, default: true },
    ]);
  });

  it("skips headers and error lines rather than inventing a distro from them", () => {
    expect(parseWslList("Windows Subsystem for Linux has no installed distributions.\nError: 0x8007019e\n")).toEqual([]);
  });

  it("drops a name that could not be passed to --distribution", () => {
    expect(parseWslList("  ..\\..\\evil   Running   2\n")).toEqual([]);
    expect(validDistroName("Ubuntu-24.04")).toBe(true);
    expect(validDistroName("-leading-dash")).toBe(false);
    expect(validDistroName("has space")).toBe(false);
  });

  it("stops at the bound instead of reading an arbitrarily long list", () => {
    const many = Array.from({ length: 64 }, (_, index) => `  D${index}   Stopped   2`).join("\n");
    expect(parseWslList(many)).toHaveLength(32);
  });
});

describe("reading the agentd probe", () => {
  it("takes the resolved path, version and protocol", () => {
    expect(parseAgentdVersion("SYNCHORD_PROBE path /home/u/.local/bin/agentd\nagentd 0.1.0 protocol 3\n")).toEqual({
      path: "/home/u/.local/bin/agentd",
      version: "0.1.0",
      protocolVersion: 3,
    });
  });

  it("answers nothing when the output is not a Synchord service", () => {
    expect(parseAgentdVersion("bash: agentd: command not found\n")).toBeUndefined();
    expect(parseAgentdVersion("agentd 0.1.0\n")).toBeUndefined();
  });

  it("rejects an unusable path", () => {
    expect(validAgentdPath("agentd")).toBe(true);
    expect(validAgentdPath(" ")).toBe(false);
    expect(validAgentdPath("agentd\nrm -rf /")).toBe(false);
  });
});

describe("turning failures into something actionable", () => {
  it("names the distribution, the missing subsystem and the missing service", () => {
    expect(classifyWslText("There is no distribution with the supplied name.")).toBe("distroMissing");
    expect(classifyWslText("Error code: Wsl/Service/CreateInstance/... not installed")).toBe("wslNotInstalled");
    expect(classifyWslText("WSL has no installed distributions")).toBe("noDistros");
    expect(classifyWslText("/bin/sh: agentd: command not found")).toBe("agentdMissing");
    expect(classifyWslText("/bin/sh: agentd: Permission denied")).toBe("agentdNotExecutable");
    expect(classifyWslText("cannot execute binary file")).toBe("protocolMismatch");
    expect(classifyWslText("everything is fine")).toBeUndefined();
  });

  it("reads an exit code the same way the previous host did", () => {
    expect(classifyExit(127, false)).toBe("agentdMissing");
    expect(classifyExit(126, false)).toBe("agentdNotExecutable");
    expect(classifyExit(2, false)).toBe("protocolMismatch");
    expect(classifyExit(2, true)).toBe("agentdMissing");
    expect(classifyExit(99, true)).toBe("initializeTimeout");
    expect(classifyExit(99, false)).toBe("spawnFailed");
  });

  it("does not report a host as present when nothing was listed", () => {
    expect(classifyPresence(true, "", [])).toBe("missingWsl");
    expect(classifyPresence(false, "not installed", [])).toBe("notInstalled");
    expect(classifyPresence(false, "", [])).toBe("noDistros");
    expect(classifyPresence(false, "", [{ name: "Ubuntu", state: "running", version: 2, default: true }])).toBe("available");
  });

  /**
   * The encoding is load-bearing across the boundary.
   *
   * The workbench parses a connect failure back out of the error message, and
   * only accepts text that is a JSON object with a known reason. Anything the
   * host wraps around it degrades a sentence that says what to fix into
   * "Synchord could not start wsl.exe". This asserts the round trip through the
   * renderer's own parser rather than against a copy of its rules.
   */
  it("encodes a failure the workbench can read back", () => {
    const encoded = encodeConnectFailure(connectFailure("agentdMissing", "exit 127"));
    const parsed = parseConnectFailure(new Error(encoded));
    expect(parsed.reason).toBe("agentdMissing");
    expect(parsed.message).toContain("~/.local/bin");
    expect(parsed.detail).toBe("exit 127");
  });

  it("bounds the detail instead of forwarding an unbounded process dump", () => {
    const failure = connectFailure("installFailed", "x".repeat(4096));
    expect(failure.detail).toHaveLength(512);
  });

  it("carries no detail when the cause said nothing", () => {
    expect(connectFailure("spawnFailed").detail).toBeUndefined();
    expect(connectFailure("spawnFailed", "   ").detail).toBeUndefined();
  });
});

describe("the distribution setting", () => {
  it("is validated on Windows, where it is about to be passed to wsl.exe", () => {
    expect(normalizeDistro("Ubuntu", "win32")).toEqual({ ok: true, distro: "Ubuntu" });
    expect(normalizeDistro("  ", "win32")).toEqual({ ok: true });
    expect(normalizeDistro("C:\\Ubuntu", "win32")).toEqual({ ok: false, reason: "distroInvalid" });
  });

  /**
   * On a native host the value is ignored by the spawn entirely, so refusing a
   * connection over it would refuse one over a setting that means nothing here
   * -- and a Desktop whose settings came from a Windows install carries one.
   */
  it("is ignored on a host that already is the Agent machine", () => {
    expect(normalizeDistro("C:\\nonsense", "linux")).toEqual({ ok: true });
  });
});

describe("the carried service", () => {
  it("matches the installed one only when both are present and equal", () => {
    expect(embeddedAgentdFor("0.1.0", "0.1.0", true)).toEqual({ available: true, version: "0.1.0", matchesInstalled: true });
    expect(embeddedAgentdFor("0.1.0", "0.0.9", true).matchesInstalled).toBe(false);
    // A build with no carried service must never claim the installed one matches.
    expect(embeddedAgentdFor("0.1.0", "0.1.0", false).matchesInstalled).toBe(false);
  });
});
