import { describe, expect, it, vi } from "vitest";
import { PhoneForms } from "../../../../packages/phone-client/forms";
import { PhoneCommand } from "../../../../packages/phone-client/operations";
import { PhoneRpcError, RPC_ERRORS, type Gateway } from "../../../../packages/phone-client/gateway";

function fixture() {
  const forms = new PhoneForms(); let owner = "original", next = 0, response: unknown = { turnId: "turn" };
  const requests = vi.fn(async (_method: string, _params: Record<string, unknown>, _id?: string): Promise<unknown> => {
    if (response instanceof Error) throw response; return await response;
  });
  const gateway: Pick<Gateway, "rpc"> = { rpc: async <T,>(method: string, params: Record<string, unknown>, id?: string) => await requests(method, params, id) as T };
  return { forms, requests, response(value: unknown) { response = value; }, changeOwner() { owner = "changed"; },
    prepare: () => new PhoneCommand<{ turnId: string }>("turn.start", { sessionId: "session", prompt: forms.draft("send", "") }, `id-${++next}`, gateway,
      (retry) => { if (owner !== "original") throw new PhoneRpcError(retry ? RPC_ERRORS.outcomeUnknown : RPC_ERRORS.capabilityUnavailable, "Owner changed"); }, () => 1000) };
}
describe("native forms across navigation and acknowledgement loss", () => {
  it("keeps a draft and coalesces presses while a submitted intent is pending", async () => {
    const f = fixture(); let complete!: (value: unknown) => void;
    f.forms.edit("send", "A single message"); f.response(new Promise((resolve) => { complete = resolve; }));
    const prepare = vi.fn(f.prepare), first = f.forms.submit("send", prepare), second = f.forms.submit("send", prepare);
    expect(first).toBe(second); expect(f.forms.locked("send")).toBe(true); expect(() => f.forms.edit("send", "Changed")).toThrow();
    await Promise.resolve(); complete({ turnId: "turn" }); await first;
    expect(prepare).toHaveBeenCalledTimes(1); expect(f.requests).toHaveBeenCalledTimes(1); expect(f.forms.draft("send", "")).toBe("A single message");
    expect(f.forms.state("send")?.result).toEqual({ turnId: "turn" });
  });
  it("does not automatically resend after remount, and retries the same frozen request explicitly", async () => {
    const f = fixture(); f.forms.edit("send", "Original"); f.response(new TypeError("Acknowledgement lost"));
    await expect(f.forms.submit("send", f.prepare)).rejects.toThrow();
    expect(f.forms.unresolved().map((entry) => entry.key)).toEqual(["send"]);
    expect(() => f.forms.edit("send", "Replacement")).toThrow(); expect(() => f.forms.reset("send")).toThrow();
    // Reading a recreated screen's form never initiates a request.
    f.forms.draft("send", ""); f.forms.state("send"); await Promise.resolve(); expect(f.requests).toHaveBeenCalledTimes(1);
    f.response({ turnId: "turn" }); await f.forms.retry("send");
    expect(f.requests.mock.calls).toEqual([0, 1].map(() => ["turn.start", { sessionId: "session", prompt: "Original" }, "id-1"]));
    f.forms.reset("send"); expect(f.forms.draft("send", "")).toBe("");
  });
  it("requires an explicit state check to abandon an unknown outcome and form a new intent", async () => {
    const f = fixture(); f.forms.edit("send", "Original"); f.response(new TypeError("Lost"));
    await expect(f.forms.submit("send", f.prepare)).rejects.toThrow(); f.changeOwner();
    await expect(f.forms.retry("send")).rejects.toThrow("Owner changed"); expect(f.requests).toHaveBeenCalledTimes(1);
    expect(f.forms.state("send")?.command?.status).toBe("unknown"); expect(() => f.forms.reset("send")).toThrow();
    f.forms.reset("send", true); f.forms.edit("send", "A new decision"); expect(f.forms.unresolved()).toEqual([]);
  });
  it("refuses to clear a request in flight even after a state check", async () => {
    const f = fixture(); let complete!: (value: unknown) => void;
    f.response(new Promise((resolve) => { complete = resolve; })); const sending = f.forms.submit("send", f.prepare);
    expect(() => f.forms.reset("send", true)).toThrow(/still/); await Promise.resolve(); complete({ turnId: "turn" }); await sending;
  });
  it("keeps errors/drafts until an actual edit creates a new, separately identified intent", async () => {
    const f = fixture(); f.forms.edit("send", "Rejected"); f.response(new PhoneRpcError(RPC_ERRORS.capabilityUnavailable, "Not allowed"));
    await expect(f.forms.submit("send", f.prepare)).rejects.toThrow("Not allowed");
    expect(f.forms.draft("send", "")).toBe("Rejected"); expect(f.forms.state("send")?.error).toBe("Not allowed");
    f.forms.edit("send", "Revised"); f.response({ turnId: "next" }); await f.forms.submit("send", f.prepare);
    expect(f.requests.mock.calls[1]).toEqual(["turn.start", { sessionId: "session", prompt: "Revised" }, "id-2"]);
  });
  it("lets independently owned forms progress without overwriting one another", async () => {
    const f = fixture(); f.forms.edit("send", "Message"); f.forms.edit("approval:broker-id", "Feedback");
    await f.forms.submit("send", f.prepare); f.forms.reset("send");
    expect(f.forms.draft("approval:broker-id", "")).toBe("Feedback"); expect(f.forms.state("send")).toBeUndefined();
  });
  it("records local preparation failures without discarding the draft or sending a request", async () => {
    const f = fixture(); f.forms.edit("send", "Keep this");
    await expect(f.forms.submit("send", () => { throw new Error("Desktop disconnected"); })).rejects.toThrow("Desktop disconnected");
    expect(f.forms.locked("send")).toBe(false); expect(f.forms.state("send")?.error).toBe("Desktop disconnected"); expect(f.requests).not.toHaveBeenCalled();
    await f.forms.submit("send", f.prepare); expect(f.forms.draft("send", "")).toBe("Keep this");
  });
});
