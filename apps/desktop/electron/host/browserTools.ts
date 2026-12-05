import type { BrowserOperation } from "../../src/generated/BrowserOperation";
import type { DesktopToolContext } from "../../src/generated/DesktopToolContext";
import type { DesktopToolPrepared } from "../../src/generated/DesktopToolPrepared";
import type { DesktopToolResult } from "../../src/generated/DesktopToolResult";
import { BrowserPanes, type BrowserPageState } from "./browserPanes";
import { BrowserFailure, browsableTarget, insertableText, isBrowsableUrl } from "./browserPolicy";

interface Prepared {
  context: DesktopToolContext;
  operation: BrowserOperation;
  expected?: BrowserPageState;
  /** The site the operation is on, as an origin; none for a page off the web. */
  site?: string;
  pageId?: string;
  connection: AbortSignal;
  lifetime: AbortController;
  detach(): void;
  running: boolean;
}

function object(raw: unknown): Record<string, unknown> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new Error("Invalid browser tool request.");
  return raw as Record<string, unknown>;
}

function contextOf(raw: unknown): DesktopToolContext {
  const value = object(raw);
  for (const key of ["requestId", "sessionId", "turnId"]) {
    if (typeof value[key] !== "string" || !value[key] || value[key].length > 128) throw new Error(`Invalid browser ${key}.`);
  }
  return { requestId: value.requestId as string, sessionId: value.sessionId as string, turnId: value.turnId as string };
}

function operationOf(raw: unknown): BrowserOperation {
  const value = object(raw);
  if (value.action === "open") {
    if (typeof value.url !== "string" || value.url.length > 4096) throw new BrowserFailure("blockedTarget");
    const url = browsableTarget(value.url);
    if (!url) throw new BrowserFailure("blockedTarget");
    return { action: "open", url };
  }
  if (value.action === "inspect" || value.action === "screenshot") return { action: value.action };
  if (value.action === "click" || value.action === "type") {
    if (typeof value.reference !== "string" || !value.reference || value.reference.length > 80) throw new BrowserFailure("staleReference");
    if (value.action === "click") return { action: "click", reference: value.reference };
    const text = insertableText(value.text);
    if (text === undefined) throw new BrowserFailure("tooLarge");
    return { action: "type", reference: value.reference, text };
  }
  throw new Error("Unsupported browser operation.");
}

/**
 * The sites the person always allows the Agent on (webBrowserSettings.ts): an operation on one is asked about nowhere.
 */
export interface AgentSites {
  allows(site: string): boolean;
  allow(site: string): void;
}

const NO_SITES: AgentSites = { allows: () => false, allow: () => undefined };

/** Prepare is side-effect free; only execute consumes the one prepared action, approved or, in full access, unasked (the service decides). */
export class BrowserTools {
  private readonly pending = new Map<string, Prepared>();

  constructor(private readonly panes: BrowserPanes, private readonly show: (sessionId: string) => void, private readonly sites: AgentSites = NO_SITES) {}

  async request(method: string, params: unknown, signal: AbortSignal): Promise<DesktopToolPrepared | DesktopToolResult | null> {
    if (signal.aborted) throw new Error("The desktop connection ended.");
    if (method === "browser.prepare") return this.prepare(params, signal);
    if (method === "browser.execute") return this.execute(contextOf(params), signal);
    if (method === "browser.allow") return this.allow(contextOf(params), signal);
    throw new Error("Unsupported browser callback.");
  }

  cancel(raw: unknown, signal: AbortSignal): void {
    let context: DesktopToolContext;
    try { context = contextOf(raw); } catch { return; }
    const record = this.pending.get(context.requestId);
    if (!record || !this.matches(record, context, signal)) return;
    this.abandon(record);
  }

  private page(sessionId: string): BrowserPageState | undefined {
    return this.panes.list().find((page) => page.sessionId === sessionId);
  }

  private prepare(raw: unknown, connection: AbortSignal): DesktopToolPrepared {
    const request = object(raw);
    const context = contextOf(request.context);
    const operation = operationOf(request.operation);
    if (this.pending.has(context.requestId) || this.pending.size >= 16) throw new Error("The browser request is duplicated or the pending limit was reached.");
    const existing = this.page(context.sessionId);
    const expected = existing ? { ...existing } : undefined;
    if (expected?.owner === "user") throw new BrowserFailure("controlHeldByUser");
    // A page the user lent stays on its site: refused before asking.
    if (expected?.shared?.suspended) throw new BrowserFailure("blockedTarget", `The lent page left ${expected.shared.origin}; the user can lend it again from its tab.`);
    if (expected?.shared && operation.action === "open" && new URL(operation.url).origin !== expected.shared.origin) {
      throw new BrowserFailure("blockedTarget", `Only ${expected.shared.origin} was lent to this conversation.`);
    }
    if (operation.action !== "open" && !expected) throw new BrowserFailure("unknownBrowser");
    let description: string = operation.action;
    let target = operation.action === "open" ? operation.url : expected!.url;
    if (operation.action === "click" || operation.action === "type") {
      const element = this.panes.describeElement(expected!.browserId, operation.reference);
      if (operation.action === "type" && !element.editable) throw new BrowserFailure("notInteractive");
      description = `${operation.action} ${JSON.stringify(element.name ?? "unnamed element")} (${operation.reference})`;
      if (operation.action === "type") description += `\nReplacement text:\n${operation.text}`;
    }
    const summary = { open: "Open browser page", inspect: "Read browser page", click: "Click page element", type: "Type into page element", screenshot: "Capture browser page" }[operation.action];
    // Exact URL and exact replacement text live in the detail; only the title
    // is shortened. These describe one operation, never a session-wide grant.
    target = target.slice(0, 4096);
    const title = `${summary}: ${target.slice(0, 160)}`;
    const address = operation.action === "open" ? operation.url : expected!.url;
    const site = isBrowsableUrl(address) ? new URL(address).origin : undefined;
    const record: Prepared = { context, operation, expected, site, connection, lifetime: new AbortController(), running: false, detach: () => undefined };
    const abort = () => this.abandon(record);
    connection.addEventListener("abort", abort, { once: true });
    record.detach = () => connection.removeEventListener("abort", abort);
    this.pending.set(context.requestId, record);
    // Said plainly when the page is the user's own, signed in as the user.
    const whose = expected?.shared ? "\nThis is your own page tab, lent to this conversation." : "";
    // What the user may allow for the rest of the conversation instead of
    // once: reading pages, or acting on this one site.
    const grant = operation.action === "inspect" || operation.action === "screenshot"
      ? { kind: "read" as const, scope: "" }
      : { kind: "act" as const, scope: new URL(address).origin };
    // On a site the person always allows, reading and acting alike.
    const allowed = site !== undefined && this.sites.allows(site);
    return { title, detail: { tool: { type: "text", input: { text: `Page: ${target}\nAction: ${description}${whose}` } } }, grant, ...(allowed ? { allowed } : {}) };
  }

  /**
   * The person allowed acting on the operation's site in every conversation,
   * on its approval: the site the operation was prepared on is kept, never
   * one the service names.
   */
  private allow(context: DesktopToolContext, signal: AbortSignal): null {
    const record = this.pending.get(context.requestId);
    if (!record || !this.matches(record, context, signal) || record.running) throw new Error("The approved browser request is not pending for this owner.");
    if (record.operation.action === "inspect" || record.operation.action === "screenshot" || !record.site) throw new Error("Only acting on a site can be allowed always.");
    this.sites.allow(record.site);
    return null;
  }

  private matches(record: Prepared, context: DesktopToolContext, signal: AbortSignal): boolean {
    return record.connection === signal && record.context.sessionId === context.sessionId && record.context.turnId === context.turnId;
  }

  private async execute(context: DesktopToolContext, signal: AbortSignal): Promise<DesktopToolResult> {
    const record = this.pending.get(context.requestId);
    if (!record || !this.matches(record, context, signal) || record.running) throw new Error("The approved browser request is not pending for this owner.");
    const current = this.page(context.sessionId);
    if (current?.browserId !== record.expected?.browserId || current?.generation !== record.expected?.generation || current?.url !== record.expected?.url) {
      this.abandon(record);
      throw new BrowserFailure("staleReference");
    }
    if (current?.owner === "user") { this.abandon(record); throw new BrowserFailure("controlHeldByUser"); }
    record.running = true;
    record.pageId = current?.browserId;
    try {
      const operation = record.operation;
      if (operation.action === "open") {
        record.pageId = this.panes.open(context.sessionId, operation.url).browserId;
      }
      this.show(context.sessionId);
      const browserId = record.pageId!;
      await this.panes.ready(browserId, record.lifetime.signal);
      if (record.lifetime.signal.aborted) throw new Error("The browser request was cancelled.");
      // Manual takeover, navigation or a new inspection while the modal was
      // closing must not re-aim an operation the user already approved.
      if (operation.action !== "open") {
        const page = this.page(context.sessionId);
        if (page?.generation !== record.expected?.generation) throw new BrowserFailure("staleReference");
        if (page?.owner === "user") throw new BrowserFailure("controlHeldByUser");
      }
      let result: DesktopToolResult;
      if (operation.action === "screenshot") {
        const shot = await this.panes.screenshot(browserId);
        result = { success: true, text: JSON.stringify({ state: shot.state, width: shot.width, height: shot.height }), imageDataUrl: shot.dataUrl };
      } else {
        const value = operation.action === "inspect" ? await this.panes.inspect(browserId)
          : operation.action === "click" ? await this.panes.click(browserId, operation.reference)
          : operation.action === "type" ? await this.panes.type(browserId, operation.reference, operation.text)
          : this.page(context.sessionId);
        result = { success: true, text: JSON.stringify(value) };
      }
      if (record.lifetime.signal.aborted) throw new Error("The browser request was cancelled.");
      return result;
    } finally {
      record.detach();
      if (this.pending.get(context.requestId) === record) this.pending.delete(context.requestId);
    }
  }

  private abandon(record: Prepared): void {
    record.lifetime.abort();
    record.detach();
    if (this.pending.get(record.context.requestId) === record) this.pending.delete(record.context.requestId);
    if (record.running && record.pageId) {
      try { this.panes.stop(record.pageId); } catch { /* The page may have closed already. */ }
    }
  }
}
