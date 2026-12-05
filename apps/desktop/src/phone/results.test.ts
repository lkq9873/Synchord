import { describe, expect, it, vi } from "vitest";
import { PhoneResultError, PhoneSessionResults } from "../../../../packages/phone-client/results";

function client() {
  const rpc = vi.fn(async (_method: string, _params: Record<string, unknown>): Promise<unknown> => ({}));
  const results = new PhoneSessionResults("recorded", async <T,>(method: string, params: Record<string, unknown>): Promise<T> => await rpc(method, params) as T);
  return { results, rpc };
}

describe("typed recorded phone results", () => {
  it("uses the returned byte cursor for Unicode output and rejects a nonadvancing page", async () => {
    const f = client();
    f.rpc.mockResolvedValueOnce({ text: "你好", nextOffset: 6, end: false }).mockResolvedValueOnce({ text: "!", nextOffset: 7, end: true });
    const first = await f.results.toolOutput("tool");
    const second = await f.results.toolOutput("tool", first.nextOffset);
    expect(first.text + second.text).toBe("你好!");
    expect(f.rpc.mock.calls.map((call) => call[1])).toEqual([
      { sessionId: "recorded", toolCallId: "tool", offset: 0 }, { sessionId: "recorded", toolCallId: "tool", offset: 6 },
    ]);
    f.rpc.mockResolvedValue({ text: "", nextOffset: 6, end: false });
    await expect(f.results.toolOutput("tool", 6)).rejects.toThrow(/next offset/);
    f.rpc.mockResolvedValue({ text: "", nextOffset: 6, end: true });
    await expect(f.results.toolOutput("tool", 6)).resolves.toEqual({ text: "", nextOffset: 6, end: true });
  });

  it.each([-1, NaN, 1.5, Number.MAX_SAFE_INTEGER + 1])("refuses invalid page offsets without making a request (%s)", async (offset) => {
    const f = client(); await expect(f.results.toolOutput("tool", offset)).rejects.toBeInstanceOf(PhoneResultError);
    expect(f.rpc).not.toHaveBeenCalled();
  });

  it.each([{ nextOffset: 2, end: true }, { nextOffset: 4, end: "true" }, { nextOffset: NaN, end: true }])("refuses malformed/backward page cursors (%s)", async (page) => {
    const f = client(); f.rpc.mockResolvedValue({ text: "result", ...page });
    await expect(f.results.toolOutput("tool", 3)).rejects.toBeInstanceOf(PhoneResultError);
  });

  // What a conversation was started with, read back beside its title as on the desktop (e18ec1eb).
  it("reads a conversation's start choices and refuses malformed ones", async () => {
    const f = client(), options = { toolRestrictions: { allowTools: ["Read"], webSearchMode: "cached" }, appendSystemPrompt: "Answer briefly." };
    f.rpc.mockResolvedValue({ ...options, internal: "not exposed" });
    await expect(f.results.launchOptions()).resolves.toEqual(options);
    expect(f.rpc).toHaveBeenLastCalledWith("session.launchOptions", { sessionId: "recorded" });
    f.rpc.mockResolvedValue({ toolRestrictions: {} });
    await expect(f.results.launchOptions()).resolves.toEqual({ toolRestrictions: {} });
    for (const wrong of [{}, { toolRestrictions: { allowTools: "Read" } }, { toolRestrictions: {}, appendSystemPrompt: 3 }, { toolRestrictions: { webSearchMode: "always" } }, { toolRestrictions: { disableShell: "yes" } }]) {
      f.rpc.mockResolvedValue(wrong);
      await expect(f.results.launchOptions()).rejects.toBeInstanceOf(PhoneResultError);
    }
  });

  it("keeps image identity, checks raster data and returns only the documented fields", async () => {
    const f = client(), image = { imageId: "image", mimeType: "image/png", dataBase64: "aGk=", byteLen: 2 };
    f.rpc.mockResolvedValue({ ...image, internalPath: "not exposed" });
    await expect(f.results.toolImage("image")).resolves.toEqual(image);
    for (const wrong of [{ imageId: "different" }, { mimeType: "image/svg+xml" }, { byteLen: 3 }, { dataBase64: "!!" }, { dataBase64: "", byteLen: 0 }]) {
      f.rpc.mockResolvedValue({ ...image, ...wrong });
      await expect(f.results.toolImage("image")).rejects.toBeInstanceOf(PhoneResultError);
    }
  });

  it("distinguishes missing, empty and truncated retained task output", async () => {
    const f = client();
    f.rpc.mockResolvedValue({}); await expect(f.results.task("child")).resolves.toEqual({});
    f.rpc.mockResolvedValue({ output: { text: "" } }); await expect(f.results.task("child")).resolves.toEqual({ output: { text: "" } });
    f.rpc.mockResolvedValue({ output: { text: "retained", omittedBytes: 19, private: "not exposed" } });
    await expect(f.results.task("child")).resolves.toEqual({ output: { text: "retained", omittedBytes: 19 } });
    for (const output of [null, { text: 1 }, { text: "result", omittedBytes: -1 }]) {
      f.rpc.mockResolvedValue({ output }); await expect(f.results.task("child")).rejects.toBeInstanceOf(PhoneResultError);
    }
    expect(f.rpc.mock.calls.every(([method, params]) => method === "task.read" && JSON.stringify(params) === '{"sessionId":"recorded","taskId":"child"}')).toBe(true);
  });

  it("retains UTF-8 task ids while matching the gateway's identifier limits", async () => {
    const f = client();
    await expect(f.results.task("字".repeat(341))).resolves.toEqual({});
    await expect(f.results.task("字".repeat(342))).rejects.toThrow(/too long/);
    await expect(f.results.toolImage("字".repeat(43))).rejects.toThrow(/too long/);
    for (const id of ["", "bad\n", "\ud800"]) {
      expect(() => new PhoneSessionResults(id, async <T,>(): Promise<T> => ({} as T))).toThrow(PhoneResultError);
      await expect(f.results.toolOutput(id)).rejects.toBeInstanceOf(PhoneResultError);
      await expect(f.results.task(id)).rejects.toBeInstanceOf(PhoneResultError);
    }
    expect(f.rpc).toHaveBeenCalledTimes(1);
  });

  // The desktop's Subagents tab on the phone: what the Agent reports, read-only.
  it("reads a conversation's subagents and one subagent's own conversation, refusing what does not match", async () => {
    const f = client();
    const child = { id: "child", parentId: "recorded", name: "counter", status: "running", lastMessage: { id: "m1", turnId: "t", kind: "assistant_message", text: "Counting", contentOmitted: false } };
    f.rpc.mockResolvedValueOnce({ subagents: [child], subagentsOmitted: false });
    await expect(f.results.subagents()).resolves.toEqual({ subagents: [child], subagentsOmitted: false });
    const items = [{ id: "u1", turnId: "t", kind: "user_message", text: "Count the files", contentOmitted: false }, child.lastMessage];
    f.rpc.mockResolvedValueOnce({ subagent: child, items, itemsOmitted: true });
    await expect(f.results.subagent("child")).resolves.toEqual({ subagent: child, items, itemsOmitted: true });
    expect(f.rpc.mock.calls).toEqual([["session.subagents.list", { sessionId: "recorded" }], ["session.subagents.read", { sessionId: "recorded", subagentId: "child" }]]);
    // Another child's conversation, an unknown kind or state, or a malformed list is refused.
    for (const reply of [{ subagent: { ...child, id: "other" }, items, itemsOmitted: false }, { subagent: child, items: [{ ...items[0], kind: "secret" }], itemsOmitted: false },
      { subagent: { ...child, status: "finished" }, items: [], itemsOmitted: false }]) {
      f.rpc.mockResolvedValueOnce(reply); await expect(f.results.subagent("child")).rejects.toBeInstanceOf(PhoneResultError);
    }
    f.rpc.mockResolvedValueOnce({ subagents: [{ id: "" }], subagentsOmitted: false }); await expect(f.results.subagents()).rejects.toBeInstanceOf(PhoneResultError);
    // The gateway's limit on an id: refused before asking.
    const calls = f.rpc.mock.calls.length;
    await expect(f.results.subagent("x".repeat(257))).rejects.toThrow(/too long/);
    await expect(f.results.subagent("")).rejects.toBeInstanceOf(PhoneResultError);
    expect(f.rpc).toHaveBeenCalledTimes(calls);
  });

  it("preserves read errors for the caller without inventing empty results or retrying", async () => {
    const f = client(), missing = new Error("Recorded output unavailable"); f.rpc.mockRejectedValue(missing);
    await expect(f.results.task("child")).rejects.toBe(missing);
    expect(f.rpc).toHaveBeenCalledTimes(1);
  });
});
