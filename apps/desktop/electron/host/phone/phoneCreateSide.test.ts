/**
 * A proof that fails until
 * the phone's `session.create` is checked against the Agents of the side the
 * folder runs on -- the ones its own `agent.list` showed for that folder.
 */
import { afterEach, describe, expect, it } from "vitest";

import type { AgentDescriptor } from "../../../src/generated/AgentDescriptor";
import { gatewayFixture, rpc } from "./testOperations";

const closers: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of closers.splice(0)) await close(); });

const WINDOWS_PROJECT = "C:\\work\\site";
const agent = (id: string, name: string, available: boolean): AgentDescriptor =>
  ({ id, name, available, capabilities: [], models: [], reasoningEfforts: [] }) as unknown as AgentDescriptor;
/** The side in front (WSL): Claude Code installed, Grok Build not. */
const front = [agent("claude", "Claude Code", true), agent("grok", "Grok Build", false)];
/** Windows, where the project runs: Grok Build installed, Claude Code not. */
const windows = [agent("claude", "Claude Code", false), agent("grok", "Grok Build", true)];

async function fixture() {
  const f = await gatewayFixture();
  closers.push(f.close);
  const created: unknown[] = [];
  f.service.override((method, params) => {
    if (method === "agent.list") return { agents: front, cachedAtUnixMs: 1 };
    if (method === "session.list") return { projects: [{ workspaceRoot: "site", workspacePath: WINDOWS_PROJECT, lastOpenedAtUnixMs: 1 }], sessions: f.service.sessions };
    if (method === "session.create") { created.push(params); return { snapshot: { ...f.service.snapshot(), sessionId: "new-session" } }; }
    return undefined;
  });
  // As `ServiceHub.callForPath`: the folder's side answers for it.
  (f.service.bridge as unknown as { callForPath?: (path: string, method: string, params: unknown) => Promise<unknown> }).callForPath = async (path, method) => {
    if (method === "agent.list" && path === WINDOWS_PROJECT) return { agents: windows, cachedAtUnixMs: 1 };
    throw new Error(`unexpected ${method} for ${path}`);
  };
  return { ...f, created };
}

describe("a conversation started from the phone in the other side's project (review 4, F3)", () => {
  it("starts with an Agent the phone was shown for that folder", async () => {
    const f = await fixture();
    const listed = (await rpc(f, "agent.list", { workspacePath: WINDOWS_PROJECT })).json.result.agents as { id: string; available: boolean }[];
    expect(listed.find((entry) => entry.id === "grok")?.available).toBe(true);
    // Shown as available there, chosen, and refused against the side in front's list.
    expect((await rpc(f, "session.create", { workspacePath: WINDOWS_PROJECT, agent: "grok" })).json.result).toEqual({ sessionId: "new-session" });
  });

  it("refuses an Agent that folder's side does not have, before anything is sent", async () => {
    const f = await fixture();
    const listed = (await rpc(f, "agent.list", { workspacePath: WINDOWS_PROJECT })).json.result.agents as { id: string; available: boolean }[];
    expect(listed.find((entry) => entry.id === "claude")?.available).toBe(false);
    expect((await rpc(f, "session.create", { workspacePath: WINDOWS_PROJECT, agent: "claude" })).json.error.code).toBe(-32602);
    expect(f.created).toEqual([]);
  });
});
