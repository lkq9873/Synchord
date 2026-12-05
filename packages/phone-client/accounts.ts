import type { AgentKind } from "../../apps/desktop/src/generated/AgentKind";
import type { PhoneAccount, PhoneAgent, PhoneSideName, PhoneSignIn } from "../../apps/desktop/src/phoneContract";

type Request = <T>(method: string, params: Record<string, unknown>, id?: string) => Promise<T>;

/**
 * An Agent's account, and signing it in again or into another account, from
 * the phone (the desktop's `host/phone/signIn.ts`). The sign-in runs on the
 * computer, as its Usage page's "Sign in / switch account" does; the phone
 * reads its screen and links and types the code a sign-in page gives.
 * Presses go under a new command id each: the desktop gives a second start
 * for an Agent the sign-in already open.
 */
export class PhoneAccounts {
  constructor(private readonly request: Request, private readonly requestId: () => string) {}

  /**
   * The Agents of one side, where the desktop runs WSL's and Windows' services
   * at once (the "sides" feature): its accounts are shown one side at a time.
   */
  async agents(side: PhoneSideName): Promise<PhoneAgent[]> {
    const reply = await this.request<{ agents?: PhoneAgent[] }>("agent.list", { side });
    if (!Array.isArray(reply?.agents)) throw new Error("The desktop returned an invalid Agent catalog.");
    return reply.agents;
  }

  /** Starts the Agent's CLI on the computer to ask: a few seconds. `side`: that side's (the "sides" feature). */
  async account(agent: AgentKind, side?: PhoneSideName): Promise<PhoneAccount> {
    const reply = await this.request<{ account?: PhoneAccount }>("agent.account", side ? { agent, side } : { agent });
    if (!reply?.account || reply.account.agent !== agent) throw new Error("The desktop returned an invalid account.");
    return withWindows(reply.account);
  }

  /** `closeLive`: the Agent's running conversations are closed first (their history stays). */
  async start(agent: AgentKind, closeLive = false, side?: PhoneSideName): Promise<string> {
    const reply = await this.request<{ flowId?: string }>("agent.signIn.start", { agent, ...(closeLive ? { closeLive: true } : {}), ...(side ? { side } : {}) }, this.requestId());
    if (typeof reply?.flowId !== "string" || !reply.flowId) throw new Error("The desktop returned an invalid sign-in.");
    return reply.flowId;
  }

  async read(flowId: string): Promise<PhoneSignIn> {
    const reply = await this.request<{ signIn?: PhoneSignIn }>("agent.signIn.read", { flowId });
    const value = reply?.signIn;
    if (!value || value.flowId !== flowId || typeof value.text !== "string" || !Array.isArray(value.links)) throw new Error("The desktop returned an invalid sign-in.");
    return value;
  }

  /** One line, as if typed and Enter pressed in the sign-in's terminal; nothing is Enter alone (Muse Code waits for it before it polls). */
  async type(flowId: string, text: string): Promise<void> {
    await this.request("agent.signIn.type", { flowId, text: text.trim() }, this.requestId());
  }

  async cancel(flowId: string): Promise<void> {
    await this.request("agent.signIn.cancel", { flowId }, this.requestId());
  }
}

const REASONS = new Set<string>(["unavailable_for_auth", "native_unavailable", "no_windows", "timed_out", "output_too_large", "invalid_response", "control_error", "process_failed"]);
const percent = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0 && value <= 100;

/**
 * The account's allowance windows as far as they are well formed: a window
 * without a name is left out, a share out of range is "not measured", and a
 * desktop that sends none (one from before them) gives an account without
 * `quotas`, shown as before.
 */
function withWindows(account: PhoneAccount): PhoneAccount {
  const { quotas, quotasUnavailableReason, quotasObservedAtMs, authMethod, ...rest } = account;
  return {
    ...rest,
    ...(Array.isArray(quotas) ? { quotas: quotas.flatMap((quota) => {
      if (!quota || typeof quota.label !== "string" || !quota.label.trim()) return [];
      return [{ label: quota.label, ...(percent(quota.usedPercent) ? { usedPercent: quota.usedPercent } : {}),
        ...(percent(quota.remainingPercent) ? { remainingPercent: quota.remainingPercent } : {}),
        ...(typeof quota.resetsAt === "string" ? { resetsAt: quota.resetsAt } : {}) }];
    }) } : {}),
    ...(typeof quotasUnavailableReason === "string" && REASONS.has(quotasUnavailableReason) ? { quotasUnavailableReason } : {}),
    ...(typeof quotasObservedAtMs === "number" && Number.isFinite(quotasObservedAtMs) ? { quotasObservedAtMs } : {}),
    ...(typeof authMethod === "string" && authMethod ? { authMethod } : {}),
  };
}
