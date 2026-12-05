import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { PhoneSessionSummary } from "../../desktop/src/phoneContract";
import type { PhoneConnectionView } from "../../../packages/phone-client/connection";
import { ChatsScreen } from "../src/ui/Chats";
import { Language } from "../src/ui/strings";

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });

const session = (id: string, title: string, workspacePath: string, projectName?: string) => ({
  sessionId: id, workspaceRoot: workspacePath, workspacePath, agent: "codex", agentVersion: "fixture", transport: "native", title,
  favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2, runtime: "ready", live: false,
  pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, cancel: { available: false }, steer: { available: false } },
  ...(projectName ? { projectName } : {}),
}) as unknown as PhoneSessionSummary;

async function show(sessions: PhoneSessionSummary[]) {
  const view = { status: "open", state: { revision: 1, service: { connected: true }, catalog: { projects: [], sessions }, pending: [], tasks: null } } as unknown as PhoneConnectionView;
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value="en"><ChatsScreen view={view} active host="pc" requests={[]} notices={null}
    onOpen={() => undefined} onCreate={() => undefined} onPending={() => undefined} onReconnect={() => undefined} /></Language.Provider>));
}
const rows = () => Array.from(host.querySelectorAll("button")).map((button) => button.textContent ?? "").filter((text) => text.includes("Codex ·"));

// A project has a name of its own on the computer. The
// phone shows it where it showed the folder's, and a search finds it.
it("names a conversation's project by its own name, and its folder where it has none", async () => {
  await show([session("a", "Fix the parser", "/home/me/projects/synchord", "Synchord desktop"), session("b", "Weekly notes", "/home/me/notes")]);
  expect(rows().some((text) => text.includes("Codex · Synchord desktop"))).toBe(true);
  expect(rows().some((text) => text.includes("Codex · notes"))).toBe(true);
  // The folder's name is not shown beside the project's.
  expect(host.textContent).not.toContain("Codex · synchord");
});
