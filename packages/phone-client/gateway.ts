import type {
  PhoneBootstrap,
  PhoneHttpError,
  PhonePairResponse,
  PhoneRpcResponse,
  PhoneSocketTicket,
  PhoneNativePushRegistration,
  PhoneNativePushReceipt,
  PhoneNativePushEvent,
} from "../../apps/desktop/src/phoneContract";

/** The gateway's API. */
export const API_BASE = "/phone/api/v1";

/** What the phone keeps of its pairing: its own device token, nothing else. */
export interface StoredDevice {
  token: string;
  deviceId: string;
  name: string;
  serverId: string;
}

/** Platform storage for this phone's pairing token. */
export interface DeviceStore {
  load(): Promise<StoredDevice | undefined>;
  save(device: StoredDevice): Promise<void>;
  forget(): Promise<void>;
}

/** An HTTP refusal, in the gateway's own terms. */
export class GatewayError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly retryAfterSeconds?: number,
  ) {
    super(message);
    this.name = "GatewayError";
  }
  /** The token is no longer this phone's: revoked, or never valid. */
  get unauthorized(): boolean {
    return this.status === 401 && this.code === "unauthorized";
  }
}

/** A JSON-RPC error, with agentd's or the gateway's code kept. */
export class PhoneRpcError extends Error {
  constructor(readonly code: number, message: string) {
    super(message);
    this.name = "PhoneRpcError";
  }
}

/** The gateway's error codes that say what happened, by number. */
export const RPC_ERRORS = {
  methodNotFound: -32601,
  requestResolved: -32040,
  capabilityUnavailable: -32041,
  idempotencyConflict: -32042,
  outcomeUnknown: -32043,
  workflowUnavailable: -32044,
  responseTooLarge: -32045,
} as const;

type Fetch = typeof fetch;

async function refusal(response: Response): Promise<GatewayError> {
  let body: Partial<PhoneHttpError> | undefined;
  try {
    body = await response.json() as Partial<PhoneHttpError>;
  } catch {
    body = undefined;
  }
  const error = body?.error;
  return new GatewayError(
    response.status,
    typeof error?.code === "string" ? error.code : "http_error",
    typeof error?.message === "string" ? error.message : `HTTP ${response.status}`,
    typeof error?.retryAfterSeconds === "number" ? error.retryAfterSeconds : undefined,
  );
}

/** Exchange a pairing code from the desktop for this phone's own token. */
export async function pairDevice(code: string, name: string, request: Fetch = fetch): Promise<PhonePairResponse> {
  const response = await request(`${API_BASE}/pair`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code: normalizePairingCode(code), name: name.trim() }),
    cache: "no-store",
  });
  if (!response.ok) throw await refusal(response);
  return await response.json() as PhonePairResponse;
}

/**
 * A code as the gateway compares it: its 12 characters, without spaces or
 * hyphens. Its alphabet (Crockford's) has no O, I or L, so those are read as
 * the digits they are mistaken for.
 */
export function normalizePairingCode(code: string): string {
  return code.replace(/[\s-]+/g, "").toUpperCase().replace(/O/g, "0").replace(/[IL]/g, "1");
}

/** A code grouped for reading and typing: `ABCD-EFGH-JKMN`. */
export function groupPairingCode(code: string): string {
  return normalizePairingCode(code).slice(0, 12).replace(/(.{4})(?=.)/g, "$1-");
}

/** The calls a paired phone makes, all with its token. */
export class Gateway {
  // Wrapped: a browser refuses `fetch` called as another object's method.
  constructor(
    private readonly token: string,
    private readonly request: Fetch = (input, init) => fetch(input, init),
    private readonly requestId: () => string = newRequestId,
  ) {}

  private async send(path: string, init: RequestInit = {}): Promise<Response> {
    const response = await this.request(`${API_BASE}${path}`, {
      ...init,
      headers: { ...(init.body ? { "Content-Type": "application/json" } : {}), Authorization: `Bearer ${this.token}`, ...init.headers },
      cache: "no-store",
    });
    if (!response.ok) throw await refusal(response);
    return response;
  }

  async bootstrap(): Promise<PhoneBootstrap> {
    return await (await this.send("/bootstrap")).json() as PhoneBootstrap;
  }

  /**
   * This phone's own key to the relay's room, asked through
   * the relay; a desktop or relay from before refuses (404 or 409), and the
   * phone keeps the key it has.
   */
  async relayKey(): Promise<string> {
    const reply = await (await this.send("/relay-key", { method: "POST", body: "{}" })).json() as { key?: unknown };
    if (typeof reply?.key !== "string" || !/^[A-Za-z0-9_-]{43}$/.test(reply.key)) throw new Error("Invalid relay key");
    return reply.key;
  }

  async socketTicket(): Promise<PhoneSocketTicket> {
    return await (await this.send("/ws-ticket", { method: "POST", body: "{}" })).json() as PhoneSocketTicket;
  }

  async registerNativePush(params: PhoneNativePushRegistration): Promise<PhoneNativePushReceipt> {
    const reply = await (await this.send("/native-push-registration", { method: "PUT", body: JSON.stringify(params) })).json() as PhoneNativePushReceipt;
    if (reply?.subscribed !== true || typeof reply.registrationId !== "string"
      || !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(reply.registrationId)) throw new Error("Invalid notification enrollment receipt");
    return reply;
  }

  async unregisterNativePush(): Promise<{ subscribed: false }> {
    const reply = await (await this.send("/native-push-registration", { method: "DELETE" })).json() as { subscribed: false };
    if (reply?.subscribed !== false) throw new Error("Invalid notification removal receipt");
    return reply;
  }

  /** A notification is only a hint. Fetch its current, device-owned target;
   * opening it never answers a request or issues an operation. */
  async nativePushEvent(eventId: string): Promise<PhoneNativePushEvent> {
    if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(eventId)) throw new Error("Invalid notification event");
    return await (await this.send(`/native-push-events/${eventId}`)).json() as PhoneNativePushEvent;
  }

  /** One allowlisted method; `id` stays the same when the caller retries one. */
  async rpc<T>(method: string, params: Record<string, unknown>, id: string = this.requestId()): Promise<T> {
    const response = await this.send("/rpc", { method: "POST", body: JSON.stringify({ jsonrpc: "2.0", id, method, params }) });
    const reply = await response.json() as PhoneRpcResponse;
    if ("error" in reply) throw new PhoneRpcError(reply.error.code, reply.error.message);
    return reply.result as T;
  }

  async subscribePush(body: unknown): Promise<void> {
    await this.send("/push-subscription", { method: "PUT", body: JSON.stringify(body) });
  }

  async unsubscribePush(): Promise<void> {
    await this.send("/push-subscription", { method: "DELETE" });
  }
}

export function newRequestId(): string {
  return crypto.randomUUID();
}

/**
 * The id a command goes under. The computer does a command once for its id
 * and answers a repeat with the first outcome, so a command
 * tried again after the computer could not be reached keeps its id and is
 * not done twice. Whatever the computer did answer, done or refused, ends
 * it: the same words said again are a new command.
 */
export class CommandId {
  private kept?: { key: string; id: string };

  constructor(private readonly requestId: () => string = newRequestId) {}

  async run<T>(gateway: Pick<Gateway, "rpc">, method: string, params: Record<string, unknown>): Promise<T> {
    const key = JSON.stringify([method, params]);
    const id = this.kept?.key === key ? this.kept.id : this.requestId();
    this.kept = { key, id };
    try {
      const result = await gateway.rpc<T>(method, params, id);
      if (this.kept?.id === id) this.kept = undefined;
      return result;
    } catch (cause) {
      if (cause instanceof PhoneRpcError && this.kept?.id === id) this.kept = undefined;
      throw cause;
    }
  }
}

/** What the phone says of a refusal: the computer's words, or that it did not say. */
export function refusalWords(cause: unknown, unknown: string): string {
  if (cause instanceof PhoneRpcError && cause.code === RPC_ERRORS.outcomeUnknown) return unknown;
  return cause instanceof Error ? cause.message : String(cause);
}
