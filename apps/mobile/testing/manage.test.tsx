import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { PhoneSessionSummary } from "../../desktop/src/phoneContract";
import type { PhoneConnection, PhoneConnectionView } from "../../../packages/phone-client/connection";
import { PhoneForms } from "../../../packages/phone-client/forms";
import { ChatsScreen } from "../src/ui/Chats";
import { ConversationActions } from "../src/ui/ConversationActions";
import { Language } from "../src/ui/strings";

/**
 * What the desktop's list does with a conversation,
 * the phone does too -- favourite, rename, archive, delete -- from a long
 * press in the list or the conversation's header.
 */
(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });

const session = (id: string, title: string, overrides: Partial<PhoneSessionSummary> = {}) => ({
  sessionId: id, workspaceRoot: "/p", workspacePath: "/p", agent: "codex", agentVersion: "fixture", transport: "native", title,
  favorite: false, archived: false, createdAtUnixMs: 1, updatedAtUnixMs: 2, runtime: "ready", live: false,
  pending: { approvals: 0, inputs: 0 }, actions: { start: { available: true }, cancel: { available: false }, steer: { available: false } }, ...overrides,
}) as unknown as PhoneSessionSummary;

async function render(element: React.ReactNode) {
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value="en">{element}</Language.Provider>));
}
const button = (name: RegExp | string) => Array.from(host.querySelectorAll("button")).find((item) => typeof name === "string" ? item.getAttribute("aria-label") === name || item.textContent === name : name.test(item.textContent ?? ""))!;

it("keeps archived conversations under their own filter, and opens a conversation's actions on a long press", async () => {
  const onManage = vi.fn();
  const view = { status: "open", state: { revision: 1, service: { connected: true }, catalog: { projects: [], sessions: [session("a", "Fix the parser"), session("b", "Old notes", { archived: true })] }, pending: [], tasks: null } } as unknown as PhoneConnectionView;
  await render(<ChatsScreen view={view} active host="pc" requests={[]} notices={null} onOpen={() => undefined} onCreate={() => undefined}
    onPending={() => undefined} onReconnect={() => undefined} onManage={onManage} />);
  expect(host.textContent).toContain("Fix the parser");
  expect(host.textContent).not.toContain("Old notes");
  await act(async () => { button("Fix the parser").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true })); });
  expect(onManage).toHaveBeenCalledWith("a");
  await act(async () => { button("Archived").click(); });
  expect(host.textContent).toContain("Old notes");
  expect(host.textContent).not.toContain("Fix the parser");
});

function client(features: string[]) {
  const command = (result: unknown) => ({ run: vi.fn(async () => result), status: "completed" });
  const actions = {
    prepareFavorite: vi.fn(() => command({ accepted: true })), prepareArchive: vi.fn(() => command({ accepted: true })),
    prepareRename: vi.fn(() => command({ accepted: true })), prepareDelete: vi.fn(() => command({ deleted: true })),
  };
  return { client: { snapshot: () => ({ status: "open", ready: true, features }), actions } as unknown as PhoneConnection, actions };
}

it("favours, renames, archives and deletes, the delete after a confirmation", async () => {
  const { client: phone, actions } = client(["operations", "manage"]);
  const onClose = vi.fn(), onDeleted = vi.fn();
  const forms = new PhoneForms();
  await render(<ConversationActions client={phone} forms={forms} active session={session("a", "Fix the parser")} visible onClose={onClose} onDeleted={onDeleted} />);
  await act(async () => { button("Favorite").click(); });
  expect(actions.prepareFavorite).toHaveBeenCalledWith("a", true);
  await act(async () => { button("Archive").click(); });
  expect(actions.prepareArchive).toHaveBeenCalledWith("a", true);
  await act(async () => { button("Rename").click(); });
  const field = host.querySelector("input")!;
  await act(async () => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field, "Parser fix"); field.dispatchEvent(new Event("input", { bubbles: true })); });
  await act(async () => { button("Save").click(); });
  expect(actions.prepareRename).toHaveBeenCalledWith("a", "Parser fix");
  await act(async () => { button("Delete").click(); });
  // Nothing is deleted until the confirmation says so.
  expect(actions.prepareDelete).not.toHaveBeenCalled();
  expect(host.textContent).toContain("cannot be undone");
  const confirm = Array.from(host.querySelectorAll("[role=alert] button")).find((item) => item.textContent === "Delete") as HTMLButtonElement;
  await act(async () => { confirm.click(); });
  expect(actions.prepareDelete).toHaveBeenCalledWith("a");
  expect(onDeleted).toHaveBeenCalled();
});

it("says so, and changes nothing, where the desktop cannot manage conversations from the phone", async () => {
  const { client: phone, actions } = client(["operations"]);
  await render(<ConversationActions client={phone} forms={new PhoneForms()} active session={session("a", "Fix the parser")} visible onClose={() => undefined} />);
  expect(host.textContent).toContain("Update it on the desktop");
  expect(button("Favorite").disabled).toBe(true);
  expect(button("Delete").disabled).toBe(true);
  expect(Object.values(actions).every((action) => action.mock.calls.length === 0)).toBe(true);
});
