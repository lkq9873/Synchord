// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import App from "./App";
import type { AgentDescriptor } from "./generated/AgentDescriptor";
import type { DurableSession } from "./generated/DurableSession";
import type { SessionEvent } from "./generated/SessionEvent";

const api = vi.hoisted(() => ({ call: vi.fn(), connect: vi.fn(), listen: vi.fn(), save: vi.fn() }));
vi.mock("./rpc", async (original) => ({
  ...await original<typeof import("./rpc")>(),
  callAgentd: api.call,
  connectAgentd: api.connect,
  disconnectAgentd: vi.fn().mockResolvedValue(undefined),
  listenAgentd: api.listen,
  saveTextFile: api.save,
  listenCompanionOpenSession: vi.fn().mockResolvedValue(() => undefined),
  listenCompanionRequests: vi.fn().mockResolvedValue(() => undefined),
  probeWslHost: vi.fn().mockResolvedValue({ hostKind: "native", presence: "available", distros: [], agentd: { status: "found" }, embedded: { available: false } }),
}));

const codex: AgentDescriptor = { id: "codex", name: "Codex", available: true, capabilities: [], models: [], reasoningEfforts: [] };
const saved: DurableSession = { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", agent: "codex", agentVersion: "test", transport: "native",
  title: "Parser work", favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2 };
const events: SessionEvent[] = [
  { sessionId: "s1", seq: 1, turnId: "t1", event: { type: "turn_started", prompt: "Look at the parser", attachments: [] } },
  { sessionId: "s1", seq: 2, turnId: "t1", event: { type: "agent_message_chunk", text: "The parser splits on spaces." } },
  { sessionId: "s1", seq: 3, turnId: "t1", event: { type: "turn_completed", status: "completed", stop_reason: "end_turn" } },
];
const MARKDOWN = "# Parser work\n\n**You:** Look at the parser\n";
const writeText = vi.fn();
let complete = true;

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  complete = true;
  Element.prototype.scrollIntoView = () => undefined;
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  writeText.mockResolvedValue(undefined);
  api.save.mockResolvedValue("C:\\Users\\me\\Downloads\\Parser work.md");
  api.connect.mockResolvedValue({ protocolVersion: 1, capabilities: { bidirectionalRpc: true } });
  api.listen.mockResolvedValue(() => undefined);
  api.call.mockImplementation(async (method: string) => {
    if (method === "agent.list") return { agents: [codex] };
    if (method === "state.snapshot") return { schemaVersion: 1, settings: { preferredAgent: "codex", hiddenBuiltinAgents: [], builtinAgentOrder: ["codex", "claude", "antigravity", "grok", "muse"] },
      projects: [{ workspaceRoot: "alpha", workspacePath: "/projects/alpha", lastOpenedAtUnixMs: 2 }], sessions: [saved] };
    if (method === "session.open") return { agent: { id: "codex", name: "Codex", version: "test", protocolVersion: 1 }, openedExisting: true, nativeResumed: true, interruptedTurn: false, pendingApprovalsDropped: false,
      snapshot: { sessionId: "s1", workspaceRoot: "alpha", workspacePath: "/projects/alpha", transport: "native", runtime: "ready", seq: 3, configOptions: [], commands: [], turns: [{ turnId: "t1", status: "completed" }] } };
    if (method === "session.events") return { events, hasMore: false, snapshotSeq: 3, compactedPrefixOmitted: false };
    if (method === "session.export") return { kind: "text", markdown: MARKDOWN, historyComplete: complete };
    if (method.endsWith(".status")) return { phase: "idle", installationAttempted: false };
    if (method === "terminal.closeWorkspace") return {};
    throw new Error(`Unexpected test RPC: ${method}`);
  });
});
afterEach(cleanup);

// A conversation exported by its service (session.export): its secrets taken out, saved where the person chooses.
it("saves a conversation's export as a file from its menu, or copies it, and says what was left out", async () => {
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  fireEvent.click(screen.getByRole("button", { name: "Session actions for Parser work" }));
  fireEvent.click(screen.getByRole("button", { name: "Export…" }));
  await waitFor(() => expect(api.save).toHaveBeenCalledWith("Parser work", MARKDOWN));
  expect(api.call).toHaveBeenCalledWith("session.export", { sessionId: "s1" });
  expect(await screen.findByText("Exported to C:\\Users\\me\\Downloads\\Parser work.md. Common spellings of a credential were taken out; look it over before you share it.")).toBeTruthy();
  // Copied instead, with its earliest part gone from the record: said.
  complete = false;
  fireEvent.click(screen.getByRole("button", { name: "Session actions for Parser work" }));
  fireEvent.click(screen.getByRole("button", { name: "Copy export" }));
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(MARKDOWN));
  expect(await screen.findByText(/Copied the session export to the clipboard\. Common spellings of a credential were taken out; look it over before you share it\. Its earliest part is no longer in Synchord's record/)).toBeTruthy();
});

it("saves the open conversation from /export, and saves nothing when the dialog is cancelled", async () => {
  api.save.mockResolvedValue(null);
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Parser work/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  const box = screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Ask the agent, paste or drop files…/ });
  fireEvent.change(box, { target: { value: "/export" } });
  fireEvent.keyDown(box, { key: "Enter" });
  await waitFor(() => expect(api.save).toHaveBeenCalledWith("Parser work", MARKDOWN));
  expect(screen.queryByText(/Exported to/)).toBeNull();
});

// A conversation is named after the first words of its first message, so a
// credential typed there is in its title. The export takes it out of the
// heading; the name offered for the file is the same title.
it("offers a name for the file without the credential its title holds", async () => {
  // Made up, and written in two pieces so the public export's scan for secrets stays whole.
  const token = "ghp_" + "0123456789abcdefghijABCDEFGHIJ012345";
  const base = api.call.getMockImplementation() as (method: string, ...rest: unknown[]) => Promise<unknown>;
  api.call.mockImplementation(async (method: string, ...rest: unknown[]) => {
    if (method === "state.snapshot") return { ...(await base(method, ...rest) as object), sessions: [{ ...saved, title: `Deploy with ${token}` }] };
    if (method === "session.export") return { kind: "text", markdown: "# Deploy with [redacted]\n\n## User\n\nDeploy with [redacted]\n", historyComplete: true };
    return base(method, ...rest);
  });
  render(<App />);
  await screen.findByRole("button", { name: "Open without a message" });
  fireEvent.click(screen.getAllByRole("button", { name: /Deploy with/ })[0]);
  await screen.findByText("The parser splits on spaces.");
  fireEvent.click(screen.getByRole("button", { name: /Session actions for Deploy with/ }));
  fireEvent.click(screen.getByRole("button", { name: "Export…" }));
  await waitFor(() => expect(api.save).toHaveBeenCalled());
  expect(api.save.mock.calls[0][1]).not.toContain(token);
  expect(api.save.mock.calls[0][0], "the file name offered in the Save dialog").not.toContain(token);
});
