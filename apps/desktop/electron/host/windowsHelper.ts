/**
 * The helper that reads and operates other apps' windows for the Windows tool
 * (`resources/windows-ui.ps1`, Windows PowerShell with UI Automation): started
 * when a conversation first uses the tool, asked one thing at a time over JSON
 * lines, and stopped after it idles, hangs or misbehaves. Nothing here acts on
 * a window; `windowsTools.ts` decides what may be asked.
 */

/** A refusal or failure the helper reported, in its words. */
export class WindowsFailure extends Error {
  constructor(readonly code: string, message: string) {
    super(message);
    this.name = "WindowsFailure";
  }
}

/** The part of a child process the helper uses. */
export interface HelperProcess {
  stdin: { write(chunk: string): boolean; end(): void } | null;
  stdout: { setEncoding(encoding: "utf8"): void; on(event: "data", listener: (chunk: string) => void): unknown } | null;
  stderr: { setEncoding(encoding: "utf8"): void; on(event: "data", listener: (chunk: string) => void): unknown } | null;
  on(event: "exit", listener: (code: number | null) => void): unknown;
  on(event: "error", listener: (error: Error) => void): unknown;
  kill(): boolean;
}

export interface HelperLimits {
  /** Until it says it is ready: Windows PowerShell compiles the helper first. */
  startMs: number;
  /** One answer; the helper bounds its own work below this. */
  callMs: number;
  /** Idle time after which it is stopped. */
  idleMs: number;
}

const DEFAULT_LIMITS: HelperLimits = { startMs: 45_000, callMs: 45_000, idleMs: 10 * 60_000 };
/** An answer longer than this is not the helper's: a capture is a few MB. */
const LINE_LIMIT = 24 * 1024 * 1024;

interface Pending {
  resolve(value: unknown): void;
  reject(error: Error): void;
  timer: ReturnType<typeof setTimeout>;
}

interface Running {
  child: HelperProcess;
  ready: Promise<void>;
  pending: Map<number, Pending>;
  stderr: string;
}

export class WindowsHelper {
  private running?: Running;
  private queue: Promise<unknown> = Promise.resolve();
  private nextId = 1;
  private idle?: ReturnType<typeof setTimeout>;
  /** Advanced by every stop: what was queued before it is not sent after it. */
  private generation = 0;

  constructor(private readonly spawnHelper: () => HelperProcess, private readonly limits: HelperLimits = DEFAULT_LIMITS) {}

  /**
   * One request; requests run one after another, as the helper answers them.
   * `admit` is asked at the moment the request would be written -- after any
   * wait behind others and for the helper to start -- and throws if it must no
   * longer be sent: a request cancelled while it waited never acts.
   */
  call(op: string, params: Record<string, unknown> = {}, admit?: () => void): Promise<unknown> {
    const generation = this.generation;
    const run = this.queue.then(() => this.send(op, params, generation, admit));
    this.queue = run.catch(() => undefined);
    return run;
  }

  stop(): void {
    this.generation += 1;
    if (this.idle) clearTimeout(this.idle);
    this.idle = undefined;
    const running = this.running;
    if (!running) return;
    this.running = undefined;
    for (const pending of running.pending.values()) {
      clearTimeout(pending.timer);
      pending.reject(new WindowsFailure("stopped", "The Windows helper stopped."));
    }
    running.pending.clear();
    try { running.child.stdin?.end(); } catch { /* Already closed. */ }
    try { running.child.kill(); } catch { /* Already gone. */ }
  }

  private start(): Running {
    if (this.running) return this.running;
    const child = this.spawnHelper();
    let buffer = "";
    let ready!: () => void;
    let failed!: (error: Error) => void;
    const running: Running = {
      child,
      pending: new Map(),
      stderr: "",
      ready: new Promise<void>((resolve, reject) => { ready = resolve; failed = reject; }),
    };
    // A start that fails is reported to the caller, not left unhandled.
    running.ready.catch(() => undefined);
    const startTimer = setTimeout(() => {
      failed(new WindowsFailure("unavailable", "The Windows helper did not start in time."));
      if (this.running === running) this.stop();
    }, this.limits.startMs);
    const ended = (reason: string) => {
      clearTimeout(startTimer);
      const detail = running.stderr.trim().split(/\r?\n/).slice(-3).join(" ").slice(0, 500);
      failed(new WindowsFailure("unavailable", detail ? `${reason}: ${detail}` : reason));
      if (this.running === running) this.stop();
    };
    child.on("error", (error) => ended(`The Windows helper could not start (${error.message})`));
    child.on("exit", (code) => ended(`The Windows helper exited (code ${code ?? "none"})`));
    child.stderr?.setEncoding("utf8");
    child.stderr?.on("data", (chunk) => { running.stderr = (running.stderr + chunk).slice(-4096); });
    child.stdout?.setEncoding("utf8");
    child.stdout?.on("data", (chunk) => {
      buffer += chunk;
      if (buffer.length > LINE_LIMIT) {
        ended("The Windows helper sent more than an answer");
        return;
      }
      let end: number;
      while ((end = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, end).trim();
        buffer = buffer.slice(end + 1);
        if (!line.startsWith("{")) continue;
        let message: Record<string, unknown>;
        try { message = JSON.parse(line) as Record<string, unknown>; } catch { continue; }
        if (message.ready === 1) {
          clearTimeout(startTimer);
          ready();
          continue;
        }
        const pending = typeof message.id === "number" ? running.pending.get(message.id) : undefined;
        if (!pending) continue;
        running.pending.delete(message.id as number);
        clearTimeout(pending.timer);
        if (message.ok === true) pending.resolve(message.result);
        else pending.reject(new WindowsFailure(typeof message.code === "string" ? message.code : "failed", typeof message.message === "string" ? message.message : "The Windows helper failed."));
      }
    });
    this.running = running;
    return running;
  }

  private async send(op: string, params: Record<string, unknown>, generation: number, admit?: () => void): Promise<unknown> {
    const check = () => {
      // Queued before the helper stopped (the app quitting, a hang, the
      // service gone): dropped, not sent to a helper started for it.
      if (generation !== this.generation) throw new WindowsFailure("stopped", "The Windows helper stopped before the request was sent.");
      admit?.();
    };
    check();
    if (this.idle) clearTimeout(this.idle);
    this.idle = undefined;
    const running = this.start();
    try {
      await running.ready;
      check();
      const id = this.nextId++;
      return await new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          running.pending.delete(id);
          reject(new WindowsFailure("timeout", "The Windows helper did not answer in time."));
          // It answers in order, so one that hangs holds every later answer.
          if (this.running === running) this.stop();
        }, this.limits.callMs);
        running.pending.set(id, { resolve, reject, timer });
        running.child.stdin?.write(`${JSON.stringify({ ...params, id, op })}\n`);
      });
    } finally {
      if (this.running === running && !this.idle) {
        this.idle = setTimeout(() => this.stop(), this.limits.idleMs);
      }
    }
  }
}
