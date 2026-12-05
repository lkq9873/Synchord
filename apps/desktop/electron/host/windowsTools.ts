import type { DesktopToolContext } from "../../src/generated/DesktopToolContext";
import type { DesktopToolPrepared } from "../../src/generated/DesktopToolPrepared";
import type { DesktopToolResult } from "../../src/generated/DesktopToolResult";
import type { WindowsOperation } from "../../src/generated/WindowsOperation";

/**
 * The Windows tool on the desktop's side: other apps' windows read and
 * operated through UI Automation by `WindowsHelper`, one prepared operation
 * at a time, as the browser tool does with its pages.
 *
 * Preparing asks the helper only to describe the target, so that the approval
 * names the window, its app and the control; executing runs the prepared
 * operation once, as the user allowed it or, in a conversation in full access,
 * unasked (the service decides). Synchord's own processes are left out
 * of both, and the helper refuses password fields and sign-in prompts on its
 * own.
 */

export interface WindowsHelperLike {
  /** `admit` throws when the request must no longer be sent; the helper asks
   *  it at the moment of sending. */
  call(op: string, params?: Record<string, unknown>, admit?: () => void): Promise<unknown>;
}

interface WindowInfo {
  window: string;
  /** Its process and when that started: a closed window's handle is reused. */
  instance?: string;
  title: string;
  app: string;
  state: string;
}

interface ControlInfo {
  type: string;
  name?: string;
  states?: string[];
  password?: boolean;
  editable?: boolean;
  clickable?: boolean;
}

interface Described {
  window?: WindowInfo;
  element?: ControlInfo;
  /** For keys pressed in a window: what has its focus now. */
  focus?: ControlInfo;
}

interface Capture {
  window: WindowInfo;
  width: number;
  height: number;
  dataUrl: string;
  note?: string;
}

interface Prepared {
  context: DesktopToolContext;
  operation: WindowsOperation;
  connection: AbortSignal;
  lifetime: AbortController;
  detach(): void;
  running: boolean;
  /** The window's instance when the request was approved. */
  instance?: string;
}

const WINDOW_ID = /^\d{1,24}$/;
const REFERENCE = /^[0-9:]{1,40}$/;

function object(raw: unknown): Record<string, unknown> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new Error("Invalid Windows tool request.");
  return raw as Record<string, unknown>;
}

function contextOf(raw: unknown): DesktopToolContext {
  const value = object(raw);
  for (const key of ["requestId", "sessionId", "turnId"]) {
    if (typeof value[key] !== "string" || !value[key] || value[key].length > 128) throw new Error(`Invalid Windows ${key}.`);
  }
  return { requestId: value.requestId as string, sessionId: value.sessionId as string, turnId: value.turnId as string };
}

function operationOf(raw: unknown): WindowsOperation {
  const value = object(raw);
  if (value.action === "list") return { action: "list" };
  if (value.action === "inspect" || value.action === "screenshot") {
    if (typeof value.window !== "string" || !WINDOW_ID.test(value.window)) throw new Error("No open window has that id; list the windows again.");
    return { action: value.action, window: value.window };
  }
  if (value.action === "press") {
    if (typeof value.keys !== "string" || !value.keys || [...value.keys].length > 256) throw new Error("The keys are missing or longer than 256 characters.");
    if (typeof value.reference === "string") {
      if (!REFERENCE.test(value.reference)) throw new Error("That reference is not from the latest inspection; inspect the window again.");
      return { action: "press", reference: value.reference, keys: value.keys };
    }
    if (typeof value.window !== "string" || !WINDOW_ID.test(value.window)) throw new Error("No open window has that id; list the windows again.");
    return { action: "press", window: value.window, keys: value.keys };
  }
  if (value.action === "click" || value.action === "type") {
    if (typeof value.reference !== "string" || !REFERENCE.test(value.reference)) throw new Error("That reference is not from the latest inspection; inspect the window again.");
    if (value.action === "click") return { action: "click", reference: value.reference };
    if (typeof value.text !== "string" || [...value.text].length > 4096) throw new Error("The replacement text is missing or longer than 4096 characters.");
    return { action: "type", reference: value.reference, text: value.text };
  }
  throw new Error("Unsupported Windows operation.");
}

/** A line of the approval's detail; control characters would forge lines. */
function line(text: string, limit = 200): string {
  // eslint-disable-next-line no-control-regex
  const flat = text.replace(/[\u0000-\u001f\u007f]+/g, " ").trim();
  return flat.length > limit ? `${flat.slice(0, limit)}…` : flat;
}

function control(element: ControlInfo, reference: string): string {
  const named = element.name ? ` "${line(element.name, 120)}"` : "";
  const states = element.states?.length ? `, ${element.states.join(", ")}` : "";
  return `${line(element.type, 40)}${named} (${reference})${states}`;
}

function approval(operation: WindowsOperation, described: Described): DesktopToolPrepared {
  const text = (lines: string[]): DesktopToolPrepared["detail"] => ({ tool: { type: "text", input: { text: lines.join("\n") } } });
  // What the user may allow for the rest of the conversation instead of once:
  // reading windows, or acting in this one window.
  const read = { kind: "read", scope: "" } as const;
  if (operation.action === "list") {
    return { title: "List open windows", detail: text(["Action: read the titles of the windows open on this computer (Synchord's own left out)"]), grant: read };
  }
  const window = described.window;
  if (!window) throw new Error("No open window has that id; list the windows again.");
  const where = `${line(window.title, 160)} (${line(window.app, 60)})`;
  const heading = [`Window: ${line(window.title)}`, `App: ${line(window.app, 80)}`];
  // A grant is for this window as it is now: once its handle names another
  // window, the scope no longer matches and the user is asked.
  const act = { kind: "act", scope: window.instance ? `${window.window}@${window.instance}` : window.window } as const;
  if (operation.action === "inspect") {
    return { title: `Read window: ${where}`, detail: text([...heading, "Action: read its controls, with their names, values and states (password fields left out)"]), grant: read };
  }
  if (operation.action === "screenshot") {
    return { title: `Capture window: ${where}`, detail: text([...heading, "Action: capture it as a picture"]), grant: read };
  }
  if (operation.action === "press") {
    const receiver = operation.reference ? described.element : described.focus;
    if (operation.reference && !receiver) throw new Error("That reference is not from the latest inspection; inspect the window again.");
    if (receiver?.password) throw new Error("Password fields are off limits.");
    return {
      title: `Press keys in window: ${where}`,
      detail: text([
        ...heading,
        ...(receiver ? [operation.reference ? `Control: ${control(receiver, operation.reference)}` : `Focused control: ${control(receiver, "focus")}`] : []),
        `Keys: ${line(operation.keys, 300)}`,
        "Action: send these keys to it as window messages (the window is not brought forward, and the keyboard is not used)",
      ]),
      grant: act,
    };
  }
  const element = described.element;
  if (!element) throw new Error("That reference is not from the latest inspection; inspect the window again.");
  if (operation.action === "click") {
    if (!element.clickable) throw new Error("The control has no action a click can take without the mouse.");
    return { title: `Click in window: ${where}`, detail: text([...heading, `Control: ${control(element, operation.reference)}`, "Action: click it (its default action, through UI Automation rather than the mouse)"]), grant: act };
  }
  if (element.password) throw new Error("Password fields are off limits.");
  if (!element.editable) throw new Error("The control does not take text.");
  return {
    title: `Type in window: ${where}`,
    detail: text([...heading, `Control: ${control(element, operation.reference)}`, "Action: replace its text", "Replacement text:", operation.text]),
    grant: act,
  };
}

export class WindowsTools {
  private readonly pending = new Map<string, Prepared>();

  /**
   * `ownProcesses` lists Synchord's own processes, whose windows the helper
   * leaves out; it is asked afresh for each request.
   */
  constructor(
    private readonly helper: WindowsHelperLike,
    private readonly ownProcesses: () => number[],
    /** The user's switch in Settings; a conversation started before it went off still asks. */
    private readonly enabled: () => boolean = () => true,
  ) {}

  async request(method: string, params: unknown, signal: AbortSignal): Promise<DesktopToolPrepared | DesktopToolResult> {
    if (signal.aborted) throw new Error("The desktop connection ended.");
    if (method === "windows.prepare") return this.prepare(params, signal);
    if (method === "windows.execute") return this.execute(contextOf(params), signal);
    throw new Error("Unsupported Windows callback.");
  }

  cancel(raw: unknown, signal: AbortSignal): void {
    let context: DesktopToolContext;
    try { context = contextOf(raw); } catch { return; }
    const record = this.pending.get(context.requestId);
    if (!record || !this.matches(record, context, signal)) return;
    this.abandon(record);
  }

  private async prepare(raw: unknown, connection: AbortSignal): Promise<DesktopToolPrepared> {
    if (!this.enabled()) throw new Error("The Windows tool is switched off in Synchord's settings.");
    const request = object(raw);
    const context = contextOf(request.context);
    const operation = operationOf(request.operation);
    if (this.pending.has(context.requestId) || this.pending.size >= 16) throw new Error("The Windows request is duplicated or the pending limit was reached.");
    const record: Prepared = { context, operation, connection, lifetime: new AbortController(), running: false, detach: () => undefined };
    const abort = () => this.abandon(record);
    connection.addEventListener("abort", abort, { once: true });
    record.detach = () => connection.removeEventListener("abort", abort);
    // Held from here, so that the same request cannot be prepared twice
    // while the helper describes it.
    this.pending.set(context.requestId, record);
    try {
      const target = operation.action === "inspect" || operation.action === "screenshot" ? { window: operation.window }
        : operation.action === "click" || operation.action === "type" ? { reference: operation.reference }
        : operation.action === "press" ? (operation.reference ? { reference: operation.reference, keys: operation.keys } : { window: operation.window, keys: operation.keys })
        : undefined;
      const described = target
        ? await this.helper.call("describe", { ...target, owner: context.sessionId, exclude: this.ownProcesses() }, this.admit(record)) as Described
        : {};
      if (record.lifetime.signal.aborted) throw new Error("The Windows request was cancelled.");
      record.instance = described.window?.instance;
      return approval(operation, described);
    } catch (error) {
      this.abandon(record);
      throw error;
    }
  }

  private matches(record: Prepared, context: DesktopToolContext, signal: AbortSignal): boolean {
    return record.connection === signal && record.context.sessionId === context.sessionId && record.context.turnId === context.turnId;
  }

  private async execute(context: DesktopToolContext, signal: AbortSignal): Promise<DesktopToolResult> {
    const record = this.pending.get(context.requestId);
    if (!record || !this.matches(record, context, signal) || record.running) throw new Error("The approved Windows request is not pending for this owner.");
    record.running = true;
    try {
      const operation = record.operation;
      const exclude = this.ownProcesses();
      const owner = context.sessionId;
      const admit = this.admit(record);
      // Switched off between the approval and now: refused before waiting.
      admit();
      let result: DesktopToolResult;
      // An operation on a window acts only on the window it was approved for.
      const instance = record.instance ? { instance: record.instance } : {};
      if (operation.action === "screenshot") {
        const shot = await this.helper.call("screenshot", { window: operation.window, exclude, ...instance }, admit) as Capture;
        result = { success: true, text: JSON.stringify({ window: shot.window, width: shot.width, height: shot.height, ...(shot.note ? { note: shot.note } : {}) }), imageDataUrl: shot.dataUrl };
      } else {
        const params = operation.action === "list" ? { exclude }
          : operation.action === "inspect" ? { window: operation.window, owner, exclude, ...instance }
          : operation.action === "click" ? { reference: operation.reference, owner, exclude }
          : operation.action === "press" ? { ...(operation.reference ? { reference: operation.reference } : { window: operation.window, ...instance }), keys: operation.keys, owner, exclude }
          : { reference: operation.reference, text: operation.text, owner, exclude };
        result = { success: true, text: JSON.stringify(await this.helper.call(operation.action, params, admit)) };
      }
      // Stopping the turn cannot recall what the helper already did; the
      // Agent is simply not told of it as a result.
      if (record.lifetime.signal.aborted) throw new Error("The Windows request was cancelled.");
      return result;
    } finally {
      record.detach();
      if (this.pending.get(context.requestId) === record) this.pending.delete(context.requestId);
    }
  }

  /**
   * Whether a request may still reach the helper, asked again the moment it
   * would be written: not once it was cancelled (its turn stopped, the service
   * gone) or the tool was switched off while it waited.
   */
  private admit(record: Prepared): () => void {
    return () => {
      if (record.lifetime.signal.aborted) throw new Error("The Windows request was cancelled.");
      if (!this.enabled()) throw new Error("The Windows tool is switched off in Synchord's settings.");
    };
  }

  private abandon(record: Prepared): void {
    record.lifetime.abort();
    record.detach();
    if (this.pending.get(record.context.requestId) === record) this.pending.delete(record.context.requestId);
  }
}
