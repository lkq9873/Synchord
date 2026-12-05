import { describe, expect, it } from "vitest";

import { requiresDangerousConfigConfirmation } from "./dangerousConfig";

const sources = import.meta.glob("./App.tsx", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const app = sources["./App.tsx"];

/** The body of one `async function name(` in App.tsx, comments stripped. */
function functionBody(source: string, name: string): string {
  const start = source.indexOf(`async function ${name}(`);
  expect(start, `${name} is not in App.tsx`).toBeGreaterThan(-1);
  let depth = 0;
  let end = start;
  for (let at = source.indexOf("{", start); at < source.length; at += 1) {
    if (source[at] === "{") depth += 1;
    else if (source[at] === "}") {
      depth -= 1;
      if (depth === 0) { end = at; break; }
    }
  }
  return source
    .slice(start, end)
    .split("\n")
    .filter((line) => !line.trim().startsWith("//") && !line.trim().startsWith("*") && !line.trim().startsWith("/*"))
    .join("\n");
}

describe("choosing an approval policy at launch", () => {
  /**
   * Grok Build takes its approval policy as a process flag: `grok agent
   * --always-approve`. An earlier decision rejected the `/always-approve` command because it
   * reported `yolo: true` for `on`, `off`, and bare alike, so there is no
   * reversible setter — which is why this is a creation-time choice and the
   * composer shows it as New-session-only rather than offering a change it
   * cannot make.
   *
   * Both halves are asserted against `createSession` alone. A guard reading the
   * whole file would pass on the confirmation state existing somewhere, and the
   * session would still be created without ever asking.
   */
  const createSession = functionBody(app, "createSession");

  it("asks before creating a session whose approvals are off", () => {
    expect(
      createSession,
      "createSession never consults the safety layer, so --always-approve reaches the command line unasked",
    ).toContain('requiresDangerousConfigConfirmation(selectedAgent, "permission_mode", selectedPermissionMode)');
    expect(
      createSession,
      "the confirmation is consulted and then not acted on",
    ).toMatch(/setDangerousConfig\(\{ configId: "permission_mode", value: selectedPermissionMode, launch: \{ prompt: initialPrompt \} \}\)/);
  });

  it("sends the chosen mode to agentd", () => {
    // A picker that changes nothing is worse than no picker: the dialog would
    // report a policy the process is not running under.
    expect(createSession).toMatch(/permissionMode: .*selectedPermissionMode \|\| undefined/);
  });

  it("only Grok's own value is the one the dialog can pick", () => {
    // The picker offers whatever the descriptor advertises, and agentd builds
    // that list from the same constant as the launch flag. What has to hold
    // here is that the value the picker would send is the one the safety layer
    // recognises — they were separate lists until they were measured.
    expect(requiresDangerousConfigConfirmation("grok", "permission_mode", "always-approve")).toBe(true);
    expect(requiresDangerousConfigConfirmation("grok", "permission_mode", "default")).toBe(false);
  });
});
