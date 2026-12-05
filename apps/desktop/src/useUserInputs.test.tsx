// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useUserInputs } from "./useUserInputs";
const event=(id: string) => ({ id, method:"input.request", params:{ inputId:id, sessionId:"session", turnId:"turn", title:"Question", fields:[] } });
describe("user input queue", () => {
  it("deduplicates delivery and cancellation clears exactly one wait", async () => {
    const respond=vi.fn().mockResolvedValue(undefined);const hook=renderHook(()=>useUserInputs(true,respond));
    act(()=>{hook.result.current.enqueue(event("a"));hook.result.current.enqueue(event("a"));hook.result.current.enqueue(event("b"));});expect(hook.result.current.queue).toHaveLength(2);
    act(()=>hook.result.current.dismiss("a"));expect(hook.result.current.queue.map(p=>p.rpcId)).toEqual(["b"]);expect(respond).toHaveBeenCalledWith("a",{action:"cancel",values:{}});
    act(()=>hook.result.current.clearSession("session"));expect(hook.result.current.queue).toHaveLength(0);hook.unmount();
  });
  it("late reply completion cannot clear a new connection’s prompt", async () => {
    let done!:()=>void;const respond=vi.fn().mockImplementation(()=>new Promise<void>(resolve=>{done=resolve;}));
    const hook=renderHook(({connected})=>useUserInputs(connected,respond),{initialProps:{connected:true}});
    act(()=>hook.result.current.enqueue(event("a")));let answer!:Promise<void>;act(()=>{answer=hook.result.current.answer({action:"decline",values:{}});});
    hook.rerender({connected:false});hook.rerender({connected:true});act(()=>hook.result.current.enqueue(event("b")));await act(async()=>{done();await answer;});expect(hook.result.current.queue[0].rpcId).toBe("b");hook.unmount();
  });

  // The host shares questions with a paired phone and keys each one; its own dismissals carry the key.
  const keyed = (id: string, requestId: string, connectionId: string) => ({ ...event(id), requestId, connectionId });
  it("answers with the host's keys, and leaves the host's own dismissals unanswered", async () => {
    const respond = vi.fn().mockResolvedValue(undefined);
    const hook = renderHook(() => useUserInputs(true, respond));
    act(() => { hook.result.current.enqueue(keyed("a", "r1", "c1")); hook.result.current.enqueue(keyed("a", "r1", "c1")); hook.result.current.enqueue(keyed("b", "r2", "c1")); });
    expect(hook.result.current.queue).toHaveLength(2);
    await act(async () => { await hook.result.current.answer({ action: "decline", values: {} }); });
    expect(respond).toHaveBeenCalledWith("a", { action: "decline", values: {} }, { requestId: "r1", connectionId: "c1" });
    // Answered on the phone: the host says so, and waits for nothing more.
    act(() => hook.result.current.dismiss("b", { requestId: "r2", connectionId: "c1" }));
    expect(hook.result.current.queue).toHaveLength(0);
    expect(respond).toHaveBeenCalledTimes(1);
    // Another generation's dismissal of the same id is not this question's.
    act(() => hook.result.current.enqueue(keyed("c", "r3", "c1")));
    act(() => hook.result.current.dismiss("c", { requestId: "r0" }));
    expect(hook.result.current.queue.map((p) => p.requestId)).toEqual(["r3"]);
    hook.unmount();
  });
  it("keeps one service's question when the other's arrives (two services)", () => {
    const respond = vi.fn().mockResolvedValue(undefined);
    const hook = renderHook(() => useUserInputs(true, respond));
    act(() => hook.result.current.enqueue({ ...keyed("a", "r1", "wsl"), liveConnections: "windows+wsl" }));
    act(() => hook.result.current.enqueue({ ...keyed("b", "r2", "windows"), liveConnections: "windows+wsl" }));
    expect(hook.result.current.queue.map((p) => p.requestId)).toEqual(["r1", "r2"]);
    hook.unmount();
  });

  it("drops an earlier connection's questions, and does not call a settled answer a failure", async () => {
    const respond = vi.fn().mockRejectedValue(new Error("remote RPC error -32040: This request is no longer pending."));
    const hook = renderHook(() => useUserInputs(true, respond));
    act(() => hook.result.current.enqueue(keyed("a", "r1", "c1")));
    act(() => hook.result.current.enqueue(keyed("a", "r2", "c2")));
    expect(hook.result.current.queue.map((p) => p.requestId)).toEqual(["r2"]);
    await act(async () => { await hook.result.current.answer({ action: "decline", values: {} }); });
    expect(hook.result.current.queue).toHaveLength(0);
    expect(hook.result.current.failed).toBe(false);
    hook.unmount();
  });
});
