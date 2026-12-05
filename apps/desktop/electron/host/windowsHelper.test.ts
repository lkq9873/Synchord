import { EventEmitter } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";
import { WindowsFailure, WindowsHelper, type HelperProcess } from "./windowsHelper";

/** A stand-in for the PowerShell helper: it records what it is sent and
 * answers as the test says. */
class FakeHelper extends EventEmitter implements HelperProcess {
  readonly sent: Array<Record<string, unknown>> = [];
  killed = false;
  private readonly out = new EventEmitter();
  private readonly err = new EventEmitter();
  stdin = {
    write: (chunk: string) => {
      for (const line of chunk.split("\n").filter(Boolean)) this.sent.push(JSON.parse(line) as Record<string, unknown>);
      return true;
    },
    end: () => undefined,
  };
  stdout = { setEncoding: () => undefined, on: (_event: "data", listener: (chunk: string) => void) => this.out.on("data", listener) };
  stderr = { setEncoding: () => undefined, on: (_event: "data", listener: (chunk: string) => void) => this.err.on("data", listener) };
  kill(): boolean {
    this.killed = true;
    this.emit("exit", null);
    return true;
  }
  say(message: unknown): void {
    this.out.emit("data", `${JSON.stringify(message)}\n`);
  }
  complain(text: string): void {
    this.err.emit("data", text);
  }
}

function setup(limits = { startMs: 1_000, callMs: 1_000, idleMs: 5_000 }) {
  const started: FakeHelper[] = [];
  const helper = new WindowsHelper(() => {
    const child = new FakeHelper();
    started.push(child);
    return child;
  }, limits);
  return { helper, started };
}

async function settle(): Promise<void> {
  for (let index = 0; index < 5; index += 1) await Promise.resolve();
}

afterEach(() => vi.useRealTimers());

describe("the Windows helper process", () => {
  it("starts on first use, waits until it is ready and matches answers to requests", async () => {
    const { helper, started } = setup();
    const answer = helper.call("list", { exclude: [7] });
    await settle();
    expect(started).toHaveLength(1);
    expect(started[0].sent).toEqual([]);
    started[0].say({ ready: 1 });
    await settle();
    expect(started[0].sent).toEqual([{ exclude: [7], id: 1, op: "list" }]);
    // Anything that is not an answer is not taken for one.
    started[0].say({ id: 99, ok: true, result: "stray" });
    started[0].say({ id: 1, ok: true, result: { windows: [] } });
    await expect(answer).resolves.toEqual({ windows: [] });
  });

  it("reports the helper's refusal in its words", async () => {
    const { helper, started } = setup();
    const answer = helper.call("type", { reference: "1:2", text: "x" });
    await settle();
    started[0].say({ ready: 1 });
    await settle();
    started[0].say({ id: 1, ok: false, code: "password", message: "Password fields are off limits." });
    await expect(answer).rejects.toMatchObject({ code: "password", message: "Password fields are off limits." });
  });

  it("does not send a request that may no longer be sent by the time its turn comes", async () => {
    const { helper, started } = setup();
    const first = helper.call("inspect", { window: "1" });
    let cancelled = false;
    const second = helper.call("click", { reference: "1:1" }, () => {
      if (cancelled) throw new Error("The Windows request was cancelled.");
    });
    await settle();
    started[0].say({ ready: 1 });
    await settle();
    cancelled = true;
    started[0].say({ id: 1, ok: true, result: {} });
    await expect(first).resolves.toEqual({});
    await expect(second).rejects.toThrow("cancelled");
    expect(started[0].sent.map((message) => message.op)).toEqual(["inspect"]);
  });

  it("drops what was queued when it stops, rather than starting again to send it", async () => {
    const { helper, started } = setup();
    const first = helper.call("inspect", { window: "1" });
    const queued = helper.call("type", { reference: "1:2", text: "x" });
    await settle();
    started[0].say({ ready: 1 });
    await settle();
    helper.stop();
    await expect(first).rejects.toMatchObject({ code: "stopped" });
    await expect(queued).rejects.toMatchObject({ code: "stopped" });
    expect(started).toHaveLength(1);
    expect(started[0].sent.map((message) => message.op)).toEqual(["inspect"]);
    // A request made after the stop starts a new helper as usual.
    const next = helper.call("list", {});
    await settle();
    expect(started).toHaveLength(2);
    started[1].say({ ready: 1 });
    await settle();
    started[1].say({ id: started[1].sent[0].id, ok: true, result: { windows: [] } });
    await expect(next).resolves.toEqual({ windows: [] });
  });

  it("asks one thing at a time", async () => {
    const { helper, started } = setup();
    const first = helper.call("inspect", { window: "1" });
    const second = helper.call("click", { reference: "1:1" });
    await settle();
    started[0].say({ ready: 1 });
    await settle();
    expect(started[0].sent.map((sent) => sent.op)).toEqual(["inspect"]);
    started[0].say({ id: 1, ok: true, result: "inspected" });
    await expect(first).resolves.toBe("inspected");
    await settle();
    expect(started[0].sent.map((sent) => sent.op)).toEqual(["inspect", "click"]);
    started[0].say({ id: 2, ok: true, result: "clicked" });
    await expect(second).resolves.toBe("clicked");
  });

  it("says why it could not start, and starts afresh next time", async () => {
    const { helper, started } = setup();
    const answer = helper.call("list");
    await settle();
    started[0].complain("Add-Type : Cannot add type. Compilation errors occurred.\n");
    started[0].emit("exit", 1);
    await expect(answer).rejects.toThrow("Compilation errors occurred");
    const again = helper.call("list");
    await settle();
    expect(started).toHaveLength(2);
    started[1].say({ ready: 1 });
    await settle();
    started[1].say({ id: 1, ok: true, result: "listed" });
    await expect(again).resolves.toBe("listed");
  });

  it("stops a helper that does not answer, and one that has idled", async () => {
    vi.useFakeTimers();
    const { helper, started } = setup();
    const hung = helper.call("inspect", { window: "1" });
    await settle();
    started[0].say({ ready: 1 });
    await settle();
    const refused = expect(hung).rejects.toBeInstanceOf(WindowsFailure);
    await vi.advanceTimersByTimeAsync(1_001);
    await refused;
    expect(started[0].killed).toBe(true);
    const next = helper.call("list");
    await settle();
    expect(started).toHaveLength(2);
    started[1].say({ ready: 1 });
    await settle();
    started[1].say({ id: 2, ok: true, result: "listed" });
    await expect(next).resolves.toBe("listed");
    await vi.advanceTimersByTimeAsync(5_001);
    expect(started[1].killed).toBe(true);
  });

  it("gives up on a helper that never says it is ready", async () => {
    vi.useFakeTimers();
    const { helper, started } = setup();
    const answer = helper.call("list");
    await settle();
    const refused = expect(answer).rejects.toThrow("did not start in time");
    await vi.advanceTimersByTimeAsync(1_001);
    await refused;
    expect(started[0].killed).toBe(true);
  });
});
