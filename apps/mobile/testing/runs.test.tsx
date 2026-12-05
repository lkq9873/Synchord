import { act, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { PhoneRunSummary, PhoneState } from "../../desktop/src/phoneContract";
import type { CollaborationRun } from "../../desktop/src/generated/CollaborationRun";
import type { RunMember } from "../../desktop/src/generated/RunMember";
import type { PhoneConnection } from "../../../packages/phone-client/connection";
import { PhoneForms } from "../../../packages/phone-client/forms";
import { RunScreen } from "../src/ui/Runs";
import { TasksScreen } from "../src/ui/Tasks";
import { Language } from "../src/ui/strings";

/**
 * Collaboration on the phone: a section
 * atop Tasks, a run's page with its ranking and presses, a discussion's page
 * with its next speaker the person's choice.
 */
(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined, host: HTMLDivElement;
afterEach(async () => { if (root) await act(async () => root!.unmount()); root = undefined; host?.remove(); });

async function render(element: React.ReactNode) {
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => root!.render(<Language.Provider value="en">{element}</Language.Provider>));
}
const button = (name: RegExp | string) => Array.from(host.querySelectorAll("button, [role=button]")).find((item) =>
  typeof name === "string" ? item.getAttribute("aria-label") === name || item.textContent === name : name.test(item.getAttribute("aria-label") ?? item.textContent ?? "")) as HTMLElement;
const none = { files: [], filesOmitted: 0, diff: "", diffBytes: 0, diffTruncated: false, tree: null, problem: null };
/** Renders again as the forms change, as the workbench around every page does. */
function Live({ forms, children }: { forms: PhoneForms; children: () => React.ReactNode }) {
  useSyncExternalStore(forms.subscribe, forms.snapshot, forms.snapshot);
  return <>{children()}</>;
}

function member(memberId: string, agent: RunMember["selection"]["agent"], status: RunMember["status"], files = 0): RunMember {
  return { memberId, selection: { agent, model: "m", reasoningEffort: null, permissionMode: null }, status, sessionId: `s-${memberId}`, turnId: null, worktreePath: null,
    check: status === "completed" ? { status: "passed", exitCode: 0, stdoutTail: "", stderrTail: "", outputBytes: 0, outputTruncated: false, elapsedMs: 1 } : null,
    changes: { ...none, files: Array.from({ length: files }, (_, index) => ({ path: `f${index}.ts`, status: "M", added: 3, removed: 1 })) as never }, lastMessage: null, detail: null };
}

function summary(runId: string, kind: PhoneRunSummary["kind"], change: Partial<PhoneRunSummary> = {}): PhoneRunSummary {
  return { runId, kind, task: "Limit the login endpoint", status: "running", workspacePath: "/w/app", originSessionId: null,
    members: [{ memberId: "a", agent: "codex", status: "completed", sessionId: "s-a" }, { memberId: "b", agent: "claude", status: "running", sessionId: "s-b" }],
    version: 1, createdAtUnixMs: 1, updatedAtUnixMs: 1, ...change };
}

function client(view?: { run: CollaborationRun; trimmed: boolean }) {
  const command = () => ({ run: vi.fn(async () => ({ runId: "r", version: 2, status: "running" })), status: "completed" });
  const actions = { prepareRun: vi.fn(command), prepareRunAdopt: vi.fn(command), prepareRunSpeak: vi.fn(command) };
  const phone = { snapshot: () => ({ status: "open", ready: true, features: ["runs", "operations"] }), actions, generation: 1,
    readRun: vi.fn(async () => view) } as unknown as PhoneConnection;
  return { phone, actions };
}

it("lists the runs atop Tasks, those at work first as the desktop keeps them, and opens one", async () => {
  const onOpenRun = vi.fn();
  const state = { revision: 1, service: { connected: true }, catalog: { projects: [], sessions: [] }, pending: [], tasks: [],
    workflows: { revision: 0, observing: true, runs: [] },
    runs: { observing: true, runs: [summary("c", "competition"), summary("d", "discussion", { members: [{ memberId: "a", agent: "codex", status: "ready", sessionId: null }],
      discussion: { contributions: 2 } })] } } as unknown as PhoneState;
  const { phone } = client();
  await render(<TasksScreen client={phone} forms={new PhoneForms()} active state={state} onOpen={() => undefined} onOpenRun={onOpenRun} />);
  expect(host.textContent).toContain("Collaboration");
  expect(host.textContent).toContain("Competition · Limit the login endpoint");
  // Members as they stand, and how many are done.
  expect(host.textContent).toContain("Codex done · Claude Code working");
  expect(host.textContent).toContain("1/2 done");
  expect(host.textContent).toContain("Your turn to choose");
  // Nothing about there being no tasks while runs are listed.
  expect(host.textContent).not.toContain("No tasks");
  await act(async () => { button("Competition · Limit the login endpoint").click(); });
  expect(onOpenRun).toHaveBeenCalledWith("c");
});

it("shows a ranked competition and adopts the first version once confirmed", async () => {
  const run = { runId: "c", originSessionId: null, workspacePath: "/w/app", task: "Limit the login endpoint", status: "completed",
    members: [member("a", "codex", "completed", 1), member("b", "claude", "completed", 2)], checkCommand: null,
    judge: { agent: "claude", model: "opus", reasoningEffort: null, permissionMode: null }, judgeSessionId: null, judgeTurnId: null,
    verdict: { source: "judge", rawText: null, detail: null, ranking: [{ memberId: "b", rank: 1, reason: "Covers concurrent requests." }, { memberId: "a", rank: 2, reason: "Counts in memory." }] },
    adoption: null, detail: null, version: 3, createdAtUnixMs: 1, updatedAtUnixMs: 2 } as unknown as CollaborationRun;
  const { phone, actions } = client({ run, trimmed: true });
  const forms = new PhoneForms();
  await render(<RunScreen client={phone} forms={forms} active summary={summary("c", "competition", { status: "completed", version: 3 })} onBack={() => undefined} onOpenConversation={() => undefined} />);
  await act(async () => { await Promise.resolve(); });
  expect(host.textContent).toContain("Covers concurrent requests.");
  expect(host.textContent).toContain("Claude Code judged");
  expect(host.textContent).toContain("Changed 2 files · +6 −2");
  // The patch itself stays on the computer.
  expect(host.textContent).toContain("The changes themselves show on the computer.");
  await act(async () => { button("Adopt the first").click(); });
  expect(host.textContent).toContain("Adopt this version?");
  expect(actions.prepareRunAdopt).not.toHaveBeenCalled();
  const confirm = Array.from(host.querySelectorAll("[role=alert] button")).find((item) => item.textContent === "Adopt") as HTMLElement;
  await act(async () => { confirm.click(); });
  expect(actions.prepareRunAdopt).toHaveBeenCalledWith("c", "b");
});

it("has the chosen member speak in a discussion, with the person's line", async () => {
  const run = { runId: "d", originSessionId: null, workspacePath: "/w/app", task: "Middleware or gateway?", status: "running",
    members: [member("a", "codex", "ready"), member("b", "claude", "ready")], checkCommand: null, judge: null, judgeSessionId: null, judgeTurnId: null,
    verdict: null, adoption: null, detail: null, version: 4, createdAtUnixMs: 1, updatedAtUnixMs: 2,
    discussion: { activeRequestId: null, turns: [{ number: 1, requestId: "q1", memberId: "a", sessionId: "s-a", turnId: null, status: "completed",
      sentAfterTurn: 0, sentThroughTurn: 0, taskIncluded: true, delivered: true, message: null, reply: "Middleware.", replyTruncated: false, detail: null }] } } as unknown as CollaborationRun;
  const { phone, actions } = client({ run, trimmed: false });
  const forms = new PhoneForms();
  const page = summary("d", "discussion", { version: 4, discussion: { contributions: 1 } });
  await render(<Live forms={forms}>{() => <RunScreen client={phone} forms={forms} active summary={page} onBack={() => undefined} onOpenConversation={() => undefined} />}</Live>);
  await act(async () => { await Promise.resolve(); });
  expect(host.textContent).toContain("Middleware or gateway?");
  expect(host.textContent).toContain("Middleware.");
  // Claude Code has not spoken yet, so it is the one asked unless another is chosen.
  await act(async () => { forms.edit("run.speak:d", "Think of several instances."); });
  await act(async () => { button("Speak").click(); });
  expect(actions.prepareRunSpeak).toHaveBeenCalledWith("d", "b", "Think of several instances.");
  await act(async () => { button("Codex").click(); });
  await act(async () => { button("Speak").click(); });
  expect(actions.prepareRunSpeak).toHaveBeenLastCalledWith("d", "a", "");
});
