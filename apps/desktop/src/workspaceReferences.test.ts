import { describe, expect, it } from "vitest";

import {
  decodeWorkspaceReference,
  encodeWorkspaceReference,
  findWorkspaceReferences,
  parseWorkspaceReference,
} from "./workspaceReferences";

const workspace = "/home/person/projects/Synchord";

describe("parseWorkspaceReference", () => {
  it("normalizes relative and absolute workspace references", () => {
    expect(parseWorkspaceReference("./apps/desktop/src/App.tsx:562:18", workspace)).toEqual({
      path: "apps/desktop/src/App.tsx",
      line: 562,
      column: 18,
    });
    expect(parseWorkspaceReference(`${workspace}/docs/STATUS.md#L7`, workspace)).toEqual({
      path: "docs/STATUS.md",
      line: 7,
      column: undefined,
    });
  });

  it("rejects escaping, external absolute, and URL references", () => {
    expect(parseWorkspaceReference("../secret.txt:1", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("/etc/passwd:1", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("https://example.com/file.ts:2", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("apps/desktop/src/App.tsx\ncrates/agentd/src/main.rs", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("apps/desktop/src/App.tsx%0Acrates/agentd/src/main.rs", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("$XDG_STATE_HOME/synchord/state.json", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("%24XDG_STATE_HOME/synchord/state.json", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("~/synchord/state.json", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("events/*.jsonl", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("events/?.jsonl", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("events/[0-9].jsonl", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("events/{one,two}.jsonl", workspace)).toBeUndefined();
  });

  it("rejects protocol names, ambiguous basenames, and slash-joined filename lists", () => {
    expect(parseWorkspaceReference("approval.request", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("domain.rs", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("domain.rs/api.rs/rpc.rs/transport.rs", workspace)).toBeUndefined();
    expect(parseWorkspaceReference("./domain.rs", workspace)).toEqual({ path: "domain.rs", line: undefined, column: undefined });
    expect(parseWorkspaceReference("README.md", workspace)).toEqual({ path: "README.md", line: undefined, column: undefined });
    expect(parseWorkspaceReference("crates/synchord-protocol/src/domain.rs", workspace)).toEqual({
      path: "crates/synchord-protocol/src/domain.rs",
      line: undefined,
      column: undefined,
    });
  });

  it("round trips internal link payloads", () => {
    const reference = { path: "src/file name.rs", line: 12, column: 4 };
    expect(decodeWorkspaceReference(encodeWorkspaceReference(reference))).toEqual(reference);
  });
});

describe("findWorkspaceReferences", () => {
  it("finds common file and path:line forms without treating web domains as files", () => {
    expect(findWorkspaceReferences("See README.md and apps/desktop/src/App.tsx:42. Visit example.com.", workspace)).toEqual([
      { path: "README.md", start: 4, end: 13, text: "README.md", line: undefined, column: undefined },
      { path: "apps/desktop/src/App.tsx", start: 18, end: 45, text: "apps/desktop/src/App.tsx:42", line: 42, column: undefined },
    ]);
  });

  it("does not auto-link dotted protocol methods or ambiguous source basenames", () => {
    expect(findWorkspaceReferences("Reverse approval.request; files domain.rs/api.rs/rpc.rs/transport.rs; state $XDG_STATE_HOME/synchord/state.json or ${XDG_STATE_HOME}/synchord/state.json; journals events/*.jsonl.", workspace)).toEqual([]);
  });
});

describe("findWorkspaceReferences bounds its own scan", () => {
  /**
   * The defect in a second function. `.` is inside the path class, so the
   * name-plus-extension pair is ambiguous and an unbounded quantifier
   * backtracks quadratically on a long run of path-legal characters that has
   * no usable dot -- a base64 blob, a `data:` URI, a JWT. The Agent chooses
   * that text, and `RichMessage` re-parses the whole message on every streamed
   * chunk.
   *
   * The budget is deliberately loose: this asserts the growth is not
   * quadratic, not that any particular machine is fast. Unbounded, the same
   * input measured 3737ms.
   */
  it("does not backtrack quadratically on a long unbroken token", () => {
    const blob = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9wcXJzdHV2d3h5eg".repeat(915).slice(0, 64_000);
    const started = performance.now();
    findWorkspaceReferences(blob, workspace);
    findWorkspaceReferences(".".repeat(64_000), workspace);
    expect(performance.now() - started).toBeLessThan(1_500);
  });

  /**
   * The bound must not change a single result. These are the exact outputs of
   * the unbounded pattern, captured from it before the change -- including the
   * ones that are deliberately empty, where containment or the bare-basename
   * policy refuses a candidate the pattern did find.
   */
  it("returns exactly what the unbounded pattern returned", () => {
    const cases: Array<[string, string[]]> = [
      ["src/App.tsx:42", ["src/App.tsx:42"]],
      ["./a/b/c.rs:1:2", ["./a/b/c.rs:1:2"]],
      ["README.md", ["README.md"]],
      ["docs/HANDOFF.md#L10C3", ["docs/HANDOFF.md#L10C3"]],
      ["../x/y.tsx", []],
      ["Cargo.toml", ["Cargo.toml"]],
      ["x/.hidden.txt", ["x/.hidden.txt"]],
      ["file.tar.gz", []],
      ["crates/agentd/src/git.rs:2014:1", ["crates/agentd/src/git.rs:2014:1"]],
      ["see foo.rs and baz/qux.md#L3", ["baz/qux.md#L3"]],
      ["a.b.c/d.e", []],
      ["apps/desktop/src/App.tsx", ["apps/desktop/src/App.tsx"]],
      ["package-lock.json", ["package-lock.json"]],
      ["my.module.name.js", []],
      ["no-extension/file", []],
      ["not a path", []],
      ["/home/person/projects/Synchord/src/x.rs:3", ["/home/person/projects/Synchord/src/x.rs:3"]],
      ["Reverse approval.request", []],
      ["events/*.jsonl", []],
    ];
    for (const [input, expected] of cases) {
      expect(findWorkspaceReferences(input, workspace).map((match) => match.text), input).toEqual(expected);
    }
  });
});
