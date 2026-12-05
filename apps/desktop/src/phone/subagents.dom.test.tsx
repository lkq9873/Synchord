// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { LocaleProvider } from "../locale";
import type { PhoneCatalog, PhoneSessionSummary, PhoneState } from "../phoneContract";
import type { Gateway } from "./gateway";
import type { PhoneSocket } from "./socket";

// The phone build gives the shared components a callAgentd that goes through
// the gateway (phoneRpc.ts); here it is the same stand-in.
const reads = vi.hoisted(() => ({ answer: (_method: string, _params: unknown): unknown => undefined, calls: [] as Array<[string, unknown]> }));
vi.mock("../rpc", async (original) => ({
  ...(await original<typeof import("../rpc")>()),
  callAgentd: vi.fn(async (method: string, params: unknown) => { reads.calls.push([method, params]); return reads.answer(method, params); }),
}));
import { SessionScreen } from "./SessionScreen";

afterEach(() => { cleanup(); reads.calls = []; });

const summary = { sessionId: "s1", workspaceRoot: "/w", workspacePath: "/w", agent: "claude", agentVersion: "1", transport: "native", title: "Count files",
  favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 10, runtime: "ready", live: true, pending: { approvals: 0, inputs: 0 },
  actions: { start: { available: true }, cancel: { available: false }, steer: { available: false } } } as unknown as PhoneSessionSummary;
const state: PhoneState = { revision: 1, service: { connected: true, connectionId: "c1" }, catalog: { projects: [], sessions: [summary] } as unknown as PhoneCatalog,
  pending: [], tasks: [], workflows: { revision: 0, observing: false, runs: [] } };
const child = { id: "child-1", parentId: "s1", name: "file counter", taskId: "task-1", status: "running" as const,
  lastMessage: { id: "m2", turnId: "t", kind: "assistant_message" as const, text: "There are 42 files.", contentOmitted: false } };

function conversation(commands: unknown[]) {
  const gateway = { rpc: vi.fn(async (method: string) => method === "session.inspect"
    ? { session: summary, snapshot: { seq: 0, workspacePath: "/w", turns: [], configOptions: [], commands }, live: true }
    : { events: [], hasMore: false }) } as unknown as Gateway;
  const socket = { generation: 1, open: true, watch: vi.fn(async () => ({ sessionIds: ["s1"], heads: { s1: 0 } })), unwatch: vi.fn(async () => ({})) } as unknown as PhoneSocket;
  render(<LocaleProvider locale="en"><SessionScreen feeds={new Set()} gateway={gateway} onBack={vi.fn()} operations pending={[]} sessionId="s1" socket={socket} state={state} /></LocaleProvider>);
}

// What the desktop's Subagents tab shows is on the phone too.
it("shows a conversation's subagents and one subagent's own conversation, read-only, where the Agent has them", async () => {
  reads.answer = (method, params) => method === "session.subagents.list" ? { subagents: [child], subagentsOmitted: false }
    : { subagent: child, items: [{ id: "m1", turnId: "t", kind: "user_message", text: "Count the files in src", contentOmitted: false }, child.lastMessage], itemsOmitted: false };
  conversation([{ name: "agents", description: "Read this conversation's subagents", aliases: [], action: { type: "show_subagents" } }]);
  const section = (await screen.findByText("Subagents")).closest("details")!;
  // Nothing is read until it is opened.
  expect(reads.calls).toEqual([]);
  section.open = true;
  fireEvent(section, new Event("toggle"));
  fireEvent.click(await screen.findByRole("button", { name: /file counter/ }));
  await screen.findByText("Count the files in src");
  expect(screen.getByText("There are 42 files.")).toBeTruthy();
  expect(reads.calls).toEqual([["session.subagents.list", { sessionId: "s1" }], ["session.subagents.read", { sessionId: "s1", subagentId: "child-1" }]]);
  // Its stop and words are its task's, in the Tasks section.
  expect(screen.getByText("To stop it or tell it something, use its task above.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Stop/ })).toBeNull();
  expect(screen.queryByRole("textbox", { name: /file counter/ })).toBeNull();
});

it("has no subagents section where the Agent offers none", async () => {
  conversation([]);
  await waitFor(() => expect(screen.getByRole("button", { name: "Send" })).toBeTruthy());
  expect(screen.queryByText("Subagents")).toBeNull();
});
