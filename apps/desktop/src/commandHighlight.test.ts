import { describe, expect, it } from "vitest";

import { commandTokens, highlightCommand } from "./commandHighlight";

const kinds = (command: string) => commandTokens(command).filter((token) => token.kind).map((token) => `${token.kind}:${token.text}`);

describe("a command in colour", () => {
  it.each([
    "cargo test -p agentd --bin agentd git::tests",
    "timeout 900 python3 ~/run.py --steps \"a b.json\" 2>&1 | tail -20 && echo $HOME",
    "FOO=1 BAR=\"x y\" npm run build -- --watch=true; git log --oneline -5  # recent",
    "cd /repo && python3 - <<'EOF'\nimport json\nprint(json.dumps({'a': 1}))\nEOF\necho done",
    "echo $(git rev-parse HEAD) > out.txt",
    "git commit -m \"a <b> & c\" 'unclosed",
    "printf '中文 ✓'",
  ])("keeps every character of %j, in order", (command) => {
    expect(commandTokens(command).map((token) => token.text).join("")).toBe(command);
  });

  it("names each command, its flags, strings, variables and the operators between", () => {
    expect(kinds("timeout 900 python3 run.py --steps \"a b.json\" 2>&1 | tail -20 && echo $HOME")).toEqual([
      "name:timeout", "number:900", "name:python3", "flag:--steps", "string:\"a b.json\"", "op:2>&1", "op:|", "name:tail", "flag:-20", "op:&&", "name:echo", "var:$HOME",
    ]);
    expect(kinds("FOO=1 sudo apt install -y jq # why")).toEqual(["flag:FOO=", "name:sudo", "name:apt", "flag:-y", "comment:# why"]);
    expect(kinds("npm run build -- --watch=true")).toEqual(["name:npm", "flag:--watch="]);
  });

  it("leaves a here-document's body as it is, another language's text", () => {
    expect(kinds("python3 - <<'EOF'\nprint(1)  # not ours\nEOF\nls")).toEqual(["name:python3", "heredoc:<<'EOF'", "heredoc:EOF", "name:ls"]);
  });

  it("escapes the text, and draws only spans", () => {
    const html = highlightCommand("echo \"<b>&</b>\" > out");
    expect(html).toBe('<span class="cmd-name">echo</span> <span class="cmd-string">&quot;&lt;b&gt;&amp;&lt;/b&gt;&quot;</span> <span class="cmd-op">&gt;</span> out');
    expect(highlightCommand("x".repeat(20_001))).toBe("x".repeat(20_001));
  });
});
