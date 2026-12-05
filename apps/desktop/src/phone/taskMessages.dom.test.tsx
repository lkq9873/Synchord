// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { LocaleProvider } from "../locale";
import type { PhoneTaskGroup } from "../phoneContract";
import { type Gateway, PhoneRpcError, RPC_ERRORS } from "./gateway";
import { TasksSection } from "./TasksSection";

afterEach(cleanup);
function group(observing = true): PhoneTaskGroup {
  return { sessionId: "session", tasks: { observing,
    items: ["inProgress", "completed", "stopped"].map((status) => ({
      id: status, description: `${status} worker`, kind: "subagent", ambient: false, status, acceptsMessages: true,
    })), liveBackground: [{ id: "inProgress", description: "Active worker", ambient: false }],
  } };
}
const gateway = (rpc: ReturnType<typeof vi.fn>) => ({ rpc } as unknown as Gateway);

describe("messages to a task from the phone", () => {
  it("offers the shared message control on running, completed and stopped tasks, and sends only to that task", async () => {
    const rpc = vi.fn(async () => ({ accepted: true }));
    render(<LocaleProvider locale="en"><TasksSection gateway={gateway(rpc)} group={group()} operations /></LocaleProvider>);
    expect(screen.getAllByRole("textbox")).toHaveLength(3);
    const input = screen.getByLabelText<HTMLInputElement>("Message to stopped worker");
    fireEvent.change(input, { target: { value: "  Continue on the new instruction.  " } });
    fireEvent.submit(input.closest("form")!);
    await screen.findByRole("status");
    expect(rpc).toHaveBeenCalledWith("task.message", { sessionId: "session", taskId: "stopped", prompt: "Continue on the new instruction." }, expect.any(String));
    expect(input.value).toBe("");
  });
  it("retains the words on refusal and reports an unknown outcome without automatically sending again", async () => {
    const rpc = vi.fn(async () => ({ accepted: false }));
    render(<LocaleProvider locale="zh-Hans"><TasksSection gateway={gateway(rpc)} group={group()} operations /></LocaleProvider>);
    const input = screen.getByLabelText<HTMLInputElement>("发给 completed worker 的消息");
    fireEvent.change(input, { target: { value: "接着检查" } }); fireEvent.submit(input.closest("form")!);
    expect((await screen.findByRole("alert")).textContent).toBe("消息没有被接收。");
    expect(input.value).toBe("接着检查");
    rpc.mockRejectedValueOnce(new PhoneRpcError(RPC_ERRORS.outcomeUnknown, "Hidden detail"));
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("电脑没有说明这件事是否完成"));
    expect(input.value).toBe("接着检查"); expect(rpc).toHaveBeenCalledTimes(2);
  });
  it("keeps a finished subagent's own report with its task, as the desktop does", () => {
    const reported = group();
    reported.tasks!.items[1] = { ...reported.tasks!.items[1], report: { text: "## Findings\n\nThe parser drops the last line.", omittedBytes: 512 } };
    render(<LocaleProvider locale="en"><TasksSection gateway={gateway(vi.fn())} group={reported} operations /></LocaleProvider>);
    const report = screen.getByText("Its final report").closest("details")!;
    expect(report.querySelector("h2")?.textContent).toBe("Findings");
    expect(report.textContent).toContain("The parser drops the last line.");
    expect(report.textContent).toContain("512 bytes omitted");
    expect(screen.getAllByText("Its final report")).toHaveLength(1);
  });
  it("hides sending when operations or current observation are unavailable, or the task does not take words", () => {
    const props = { gateway: gateway(vi.fn()), group: group() };
    const { rerender } = render(<LocaleProvider locale="en"><TasksSection {...props} operations={false} /></LocaleProvider>);
    expect(screen.queryByRole("textbox")).toBeNull();
    rerender(<LocaleProvider locale="en"><TasksSection {...props} group={group(false)} operations /></LocaleProvider>);
    expect(screen.queryByRole("textbox")).toBeNull();
    const unsupported = group(); unsupported.tasks!.items.forEach((task) => { task.acceptsMessages = false; });
    rerender(<LocaleProvider locale="en"><TasksSection {...props} group={unsupported} operations /></LocaleProvider>);
    expect(screen.queryByRole("textbox")).toBeNull();
  });
  it("keeps a network retry's command identity and prevents a second submission while sending", async () => {
    let finish!: (value: { accepted: boolean }) => void;
    const rpc = vi.fn().mockRejectedValueOnce(new Error("Network lost"))
      .mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    render(<LocaleProvider locale="en"><TasksSection gateway={gateway(rpc)} group={group()} operations /></LocaleProvider>);
    const input = screen.getByLabelText<HTMLInputElement>("Message to completed worker");
    fireEvent.change(input, { target: { value: "Retry these words" } }); fireEvent.submit(input.closest("form")!);
    await screen.findByRole("alert");
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(input.disabled).toBe(true));
    fireEvent.submit(input.closest("form")!);
    expect(rpc).toHaveBeenCalledTimes(2);
    expect(rpc.mock.calls[0][2]).toBe(rpc.mock.calls[1][2]);
    finish({ accepted: true }); await screen.findByRole("status");
    expect(input.value).toBe("");
  });
});
